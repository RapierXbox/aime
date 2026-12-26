import { Monitor, Moon, Sun } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useThemeStore } from "@/lib/theme";
import TrustedSenders from "./TrustedSenders";

const THEMES = [
  { id: "system", name: "System", icon: Monitor },
  { id: "light", name: "Light", icon: Sun },
  { id: "dark", name: "Dark", icon: Moon },
] as const;

const ApplicationSection: React.FC = () => {
  const theme = useThemeStore((state) => state.theme);
  const setTheme = useThemeStore((state) => state.setTheme);

  return (
    <section className="flex flex-col gap-2 w-full">
      <span className="text-2xl font-heading">Application</span>
      <span className="text-xl font-heading">Theme</span>
      <div role="group" aria-label="Theme" className="flex gap-2">
        {THEMES.map((it) => (
          <Button
            key={it.id}
            variant={theme === it.id ? "default" : "outline"}
            aria-pressed={theme === it.id}
            onClick={() => setTheme(it.id)}
          >
            <it.icon />
            {it.name}
          </Button>
        ))}
      </div>
      <p className="text-xs text-muted-foreground">
        System follows the setting of your computer.
      </p>
      <TrustedSenders />
    </section>
  );
};

export default ApplicationSection;
