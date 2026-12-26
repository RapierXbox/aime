import { ChevronRight, Globe, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { byDomain, useTrustedSenders } from "@/lib/trustedSenders";

const TrustedSenders: React.FC = () => {
  const entries = useTrustedSenders((s) => s.entries);
  const untrust = useTrustedSenders((s) => s.untrust);

  return (
    <>
      <span className="text-xl font-heading mt-4">Trusted senders</span>
      <p className="text-xs text-muted-foreground">
        Remote images load without asking for mail from these. A sender address
        can be faked.
      </p>
      {entries.length === 0 ? (
        <p className="border border-dashed border-border p-3 text-sm text-muted-foreground">
          Nobody yet. Use the arrow next to “Load images” in a mail.
        </p>
      ) : (
        <div className="border border-border divide-y divide-border">
          {byDomain(entries).map(([domain, items]) => (
            <Collapsible key={domain}>
              <CollapsibleTrigger className="group flex w-full items-center gap-2 px-2 py-2 text-left text-sm hover:bg-muted">
                <ChevronRight className="size-4 shrink-0 text-muted-foreground transition-transform group-data-[state=open]:rotate-90" />
                <Globe className="size-4 shrink-0 text-muted-foreground" />
                <span className="min-w-0 truncate">{domain}</span>
                <span className="ml-auto shrink-0 text-xs text-muted-foreground">
                  {items.length === 1 ? "1 sender" : `${items.length} senders`}
                </span>
              </CollapsibleTrigger>
              <CollapsibleContent className="border-t border-border bg-muted/40">
                <ul>
                  {items.map((entry) => (
                    <li key={entry} className="flex items-center gap-2 py-1 pr-2 pl-14 text-sm">
                      <span className="min-w-0 truncate">{entry}</span>
                      <Button
                        variant="ghost"
                        size="icon-xs"
                        className="ml-auto rounded-none"
                        aria-label={`Remove ${entry}`}
                        title="Remove"
                        onClick={() => untrust(entry)}
                      >
                        <X />
                      </Button>
                    </li>
                  ))}
                </ul>
              </CollapsibleContent>
            </Collapsible>
          ))}
        </div>
      )}
    </>
  );
};

export default TrustedSenders;
