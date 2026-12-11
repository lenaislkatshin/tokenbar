use chrono::{Duration, Local};
use rusqlite::{params, Connection};
use serde::{de::DeserializeOwned, Serialize};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

struct Entry<M, T> {
    meta: M,
    resident: Option<T>,
}

/// 仅在本次运行内复用冷文件的解析结果。SQLite 临时库随连接关闭清理。
pub struct FileCache<M, T> {
    entries: HashMap<PathBuf, Entry<M, T>>,
    disk: Option<Connection>,
    read_failed: RefCell<HashSet<PathBuf>>,
}

impl<M, T> Default for FileCache<M, T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            disk: None,
            read_failed: RefCell::default(),
        }
    }
}

impl<M, T: Clone + Serialize + DeserializeOwned> FileCache<M, T> {
    pub fn keys(&self) -> impl Iterator<Item = &PathBuf> {
        self.entries.keys()
    }

    pub fn metadata(&self) -> impl Iterator<Item = &M> {
        self.entries.values().map(|entry| &entry.meta)
    }

    pub fn current_metadata(&self, path: &Path) -> Option<&M> {
        let entry = self.entries.get(path)?;
        (!self.read_failed.borrow().contains(path)).then_some(&entry.meta)
    }

    pub fn metadata_mut(&mut self, path: &Path) -> Option<&mut M> {
        self.entries.get_mut(path).map(|entry| &mut entry.meta)
    }

    pub fn has_read_failure(&self) -> bool {
        !self.read_failed.borrow().is_empty()
    }

    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) -> bool {
        let previous_len = self.entries.len();
        self.entries.retain(|path, entry| {
            let keep_entry = keep(path);
            if !keep_entry && entry.resident.is_none() {
                Self::delete(self.disk.as_ref().unwrap(), path);
            }
            keep_entry
        });
        self.read_failed
            .get_mut()
            .retain(|path| self.entries.contains_key(path));
        self.entries.len() != previous_len
    }

    pub fn insert(&mut self, path: PathBuf, meta: M, record: T) {
        let entry = Entry {
            meta,
            resident: Some(record),
        };
        if let Some(disk) = &self.disk {
            if self
                .entries
                .get(&path)
                .is_some_and(|old| old.resident.is_none())
            {
                Self::delete(disk, &path);
            }
        }
        self.read_failed.get_mut().remove(&path);
        self.entries.insert(path, entry);
    }

    pub fn get(&self, path: &Path) -> Result<Option<Cow<'_, T>>, ()> {
        let Some(entry) = self.entries.get(path) else {
            return Ok(None);
        };
        if let Some(resident) = &entry.resident {
            return Ok(Some(Cow::Borrowed(resident)));
        }
        let disk = self.disk.as_ref().unwrap();
        let read = || {
            let mut stmt = disk.prepare_cached("SELECT data FROM files WHERE path = ?1")?;
            stmt.query_row([path.as_os_str().as_encoded_bytes()], |row| {
                let raw = row.get_ref(0)?.as_blob()?;
                postcard::from_bytes(raw).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Blob,
                        Box::new(err),
                    )
                })
            })
        };
        match read() {
            Ok(record) => Ok(Some(Cow::Owned(record))),
            Err(_) => {
                self.read_failed.borrow_mut().insert(path.to_owned());
                Err(())
            }
        }
    }

    pub fn take(&mut self, path: &Path) -> Option<T> {
        if self.entries.get(path)?.resident.is_some() {
            return self.entries.remove(path)?.resident;
        }
        let record = self.get(path).ok()??.into_owned();
        self.entries.remove(path);
        self.read_failed.get_mut().remove(path);
        Self::delete(self.disk.as_ref().unwrap(), path);
        Some(record)
    }

    pub fn spill_cold(&mut self, last_modified_ms: impl Fn(&M) -> Option<u128>) {
        let cutoff = (Local::now() - Duration::days(7)).timestamp_millis().max(0) as u128;
        let mut cold = self
            .entries
            .iter_mut()
            .filter(|(_, entry)| {
                entry.resident.is_some()
                    && last_modified_ms(&entry.meta).is_some_and(|modified| modified < cutoff)
            })
            .peekable();
        if cold.peek().is_none() {
            return;
        }
        if self.disk.is_none() {
            self.disk = Self::open().ok();
        }
        let Some(disk) = &mut self.disk else {
            return;
        };
        let Ok(tx) = disk.transaction() else {
            return;
        };
        let mut saved = Vec::new();
        {
            let Ok(mut stmt) =
                tx.prepare_cached("INSERT OR REPLACE INTO files (path, data) VALUES (?1, ?2)")
            else {
                return;
            };
            for (path, entry) in cold {
                let Ok(data) = postcard::to_stdvec(entry.resident.as_ref().unwrap()) else {
                    continue;
                };
                if stmt
                    .execute(params![path.as_os_str().as_encoded_bytes(), data])
                    .is_ok()
                {
                    saved.push(entry);
                }
            }
        }
        if tx.commit().is_ok() {
            for entry in saved {
                entry.resident = None;
            }
        }
    }

    fn open() -> rusqlite::Result<Connection> {
        let disk = Connection::open("")?;
        disk.execute_batch(
            "PRAGMA cache_size = -512;
             -- 当前进程内由源文件路径索引的解析结果。
             CREATE TABLE files (
                 path BLOB PRIMARY KEY, -- 源文件路径的原生字节。
                 data BLOB NOT NULL     -- 对应文件解析结果的二进制编码。
             ) WITHOUT ROWID;",
        )?;
        Ok(disk)
    }

    fn delete(disk: &Connection, path: &Path) {
        let _ = disk
            .prepare_cached("DELETE FROM files WHERE path = ?1")
            .and_then(|mut stmt| stmt.execute([path.as_os_str().as_encoded_bytes()]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_cold_cache_reads_removes_and_replaces_records() {
        let mut cache = FileCache::default();
        let cold = PathBuf::from("cold");
        let hot = PathBuf::from("hot");
        cache.insert(cold.clone(), 1, vec![1_u64, 200]);
        cache.insert(hot.clone(), 2, vec![3]);
        cache.spill_cold(|age| (*age == 1).then_some(1));

        assert!(matches!(cache.get(&cold), Ok(Some(Cow::Owned(data))) if data == [1, 200]));
        assert!(matches!(cache.get(&hot), Ok(Some(Cow::Borrowed(data))) if data == &[3]));
        assert_eq!(cache.current_metadata(&cold), Some(&1));
        cache
            .disk
            .as_ref()
            .unwrap()
            .execute("DELETE FROM files", [])
            .unwrap();
        assert!(cache.get(&cold).is_err());
        assert!(cache.has_read_failure());
        assert!(cache.current_metadata(&cold).is_none());
        assert_eq!(cache.current_metadata(&hot), Some(&2));
        assert!(cache.take(&cold).is_none());

        cache.insert(cold.clone(), 2, vec![4]);
        assert!(!cache.has_read_failure());
        assert_eq!(cache.take(&cold), Some(vec![4]));
        assert!(cache.retain(|_| false));
        assert!(cache.get(&hot).unwrap().is_none());
    }
}
