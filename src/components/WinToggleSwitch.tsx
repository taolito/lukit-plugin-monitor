interface WinToggleSwitchProps {
  checked: boolean;
  onChange: (next: boolean) => void;
}

export function WinToggleSwitch({ checked, onChange }: WinToggleSwitchProps) {
  return (
    <div
      className="toggle-wrap"
      role="switch"
      aria-checked={checked}
      tabIndex={0}
      onClick={() => onChange(!checked)}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onChange(!checked);
        }
      }}
    >
      <span className="toggle-text">{checked ? "开" : "关"}</span>
      <div className={`toggle-track ${checked ? "on" : ""}`}>
        <div className="toggle-thumb" />
      </div>
    </div>
  );
}
