import { ReactNode } from "react";

export interface SegOption<T extends string> {
  value: T;
  label: ReactNode;
  accentColor?: string;
}

interface SegmentedControlProps<T extends string> {
  options: SegOption<T>[];
  value: T;
  onChange: (value: T) => void;
  ariaLabel?: string;
}

export function SegmentedControl<T extends string>({
  options,
  value,
  onChange,
  ariaLabel,
}: SegmentedControlProps<T>) {
  return (
    <div className="seg" role="group" aria-label={ariaLabel}>
      {options.map((opt) => (
        <button
          key={opt.value}
          type="button"
          className={`seg-btn ${value === opt.value ? "active" : ""}`}
          onClick={() => onChange(opt.value)}
        >
          {opt.accentColor && (
            <span
              style={{
                width: 2.5,
                height: 9,
                borderRadius: 1,
                background: opt.accentColor,
                display: "inline-block",
              }}
            />
          )}
          {opt.label}
        </button>
      ))}
    </div>
  );
}
