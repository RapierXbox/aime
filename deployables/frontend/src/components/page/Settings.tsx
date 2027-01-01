import AccountSection from "./settings/AccountSection";
import ApplicationSection from "./settings/ApplicationSection";
import BackupSection from "./settings/BackupSection";
import DevicesSection from "./settings/DevicesSection";
import ModelsSection from "./settings/ModelsSection";
import SearchSection from "./settings/SearchSection";
import SecuritySection from "./settings/SecuritySection";

import {
  DatabaseBackup,
  Gauge,
  KeyRound,
  LaptopMinimal,
  MonitorSmartphone,
  Search,
  User,
  type LucideProps,
} from "lucide-react";
import { useNavigationStore } from "@/lib/NavigationStore";

/// the individual sections of the settings page
export type SettingsSection =
  | "account"
  | "application"
  | "backup"
  | "devices"
  | "models"
  | "search"
  | "security";

const Settings: React.FC = () => {
  const openSettings = useNavigationStore((state) => state.openSettings);
  const currentSection = useNavigationStore((state) => state.settings);

  const CurrSectionComponent: React.FC | undefined = SECTIONS.find(
    (section) => section.id === currentSection,
  )?.component;

  if (!CurrSectionComponent)
    throw new Error(`Invalid settings section: ${currentSection}`);

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col sm:flex-row">
      <nav
        aria-label="Settings"
        id="sections"
        className="flex shrink-0 gap-1 overflow-auto border-b border-border bg-muted-secondary p-2 mr-10 sm:mr-0 sm:w-44 sm:flex-col sm:border-r sm:border-b-0 sm:px-3 sm:py-6"
      >
        {SECTIONS.map((section) => (
          <button
            key={section.id}
            type="button"
            aria-current={section.id === currentSection ? "page" : undefined}
            className="flex shrink-0 items-center gap-3 px-3 py-2.5 text-left font-heading text-sm text-secondary-foreground hover:bg-muted aria-[current=page]:bg-muted aria-[current=page]:font-medium"
            onClick={() => openSettings(section.id)}
          >
            <section.icon color="var(--muted-foreground)" size="16" />
            {section.name}
          </button>
        ))}
      </nav>
      <div
        key={currentSection}
        className="min-w-0 flex-1 overflow-y-auto p-5 sm:px-8 sm:py-7"
      >
        <div id="content" className="mx-auto w-full max-w-2xl">
          <CurrSectionComponent />
        </div>
      </div>
    </div>
  );
};

const SECTIONS: {
  name: string;
  id: SettingsSection;
  component: React.FC;
  icon: React.FC<LucideProps>;
}[] = [
  {
    name: "Application",
    id: "application",
    component: ApplicationSection,
    icon: LaptopMinimal,
  },
  { name: "Models", id: "models", component: ModelsSection, icon: Gauge },
  { name: "Account", id: "account", component: AccountSection, icon: User },
  {
    name: "Devices",
    id: "devices",
    component: DevicesSection,
    icon: MonitorSmartphone,
  },
  { name: "Search", id: "search", component: SearchSection, icon: Search },
  {
    name: "Backup",
    id: "backup",
    component: BackupSection,
    icon: DatabaseBackup,
  },
  {
    name: "Security",
    id: "security",
    component: SecuritySection,
    icon: KeyRound,
  },
];

export default Settings;
