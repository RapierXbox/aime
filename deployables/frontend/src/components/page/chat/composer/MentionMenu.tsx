import { useMemo } from "react";
import { Mail } from "lucide-react";
import {
  Popover,
  PopoverAnchor,
  PopoverContent,
} from "@/components/ui/popover";
import { cn } from "@/lib/utils";
import { optionId, type FoundMail } from "./mentions";

/** The keyboard stays in the message box, which moves `active` */
export function MentionMenu({
  id,
  anchorRect,
  mails,
  active,
  onActive,
  onPick,
  onClose,
}: {
  id: string;
  anchorRect: () => DOMRect;
  mails: FoundMail[];
  active: number;
  onActive: (index: number) => void;
  onPick: (mail: FoundMail) => void;
  onClose: () => void;
}) {
  const anchor = useMemo(
    () => ({ current: { getBoundingClientRect: anchorRect } }),
    [anchorRect],
  );
  return (
    <Popover open onOpenChange={(open) => !open && onClose()}>
      <PopoverAnchor virtualRef={anchor} />
      <PopoverContent
        id={id}
        role="listbox"
        aria-label="Mails"
        side="top"
        align="start"
        className="w-80 gap-0 p-1 motion-reduce:animate-none!"
        onOpenAutoFocus={(e) => e.preventDefault()}
        onCloseAutoFocus={(e) => e.preventDefault()}
        // the focus is meant to be outside, in the message box
        onFocusOutside={(e) => e.preventDefault()}
        onMouseDown={(e) => e.preventDefault()}
      >
        {mails.map((mail, i) => (
          <div
            key={`${mail.account_id} ${mail.message_id}`}
            id={optionId(id, i)}
            role="option"
            aria-selected={i === active}
            title={mail.subject}
            className={cn(
              "flex h-7 cursor-default items-center gap-2 px-2 text-xs select-none",
              i === active && "bg-accent text-accent-foreground",
            )}
            onMouseMove={() => i !== active && onActive(i)}
            onClick={() => onPick(mail)}
          >
            <Mail aria-hidden className="size-3.5 shrink-0 text-ai" />
            <span className="min-w-0 truncate">{mail.subject}</span>
            <span className="ml-auto max-w-2/5 shrink-0 truncate text-muted-foreground">
              {mail.from}
            </span>
          </div>
        ))}
      </PopoverContent>
    </Popover>
  );
}
