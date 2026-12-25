import { Input } from "@/components/ui/input";

const PasswordField: React.FC<{
  label: string;
  value: string;
  isNew?: boolean;
  onChange: (value: string) => void;
}> = ({ label, value, isNew, onChange }) => (
  <label className="flex flex-col gap-1 text-sm">
    {label}
    <Input
      required
      type="password"
      autoComplete={isNew ? "new-password" : "current-password"}
      value={value}
      onChange={(e) => onChange(e.target.value)}
    />
  </label>
);

export default PasswordField;
