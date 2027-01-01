import CopyButton from "@/components/CopyButton";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";

const URL = "https://chatgpt.com/settings/usage";

/** Links cannot be opened in this app, so the address is there to copy */
export function PlanUsage() {
  return (
    <p className="text-xs text-muted-foreground">
      Using ChatGPT plan{" "}
      <Popover>
        <PopoverTrigger className="underline underline-offset-2 outline-none hover:text-foreground focus-visible:text-foreground focus-visible:decoration-2">
          Manage usage
        </PopoverTrigger>
        <PopoverContent
          side="top"
          align="start"
          aria-label="Manage usage"
          className="w-auto gap-1.5 text-xs motion-reduce:animate-none!"
        >
          Open this page in your browser.
          <span className="flex items-center gap-2">
            <span className="select-all">{URL}</span>
            <CopyButton text={URL} />
          </span>
        </PopoverContent>
      </Popover>
    </p>
  );
}
