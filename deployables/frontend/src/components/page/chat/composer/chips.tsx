import type { ReactNode } from "react";
import { ClipboardList, Mail, X, type LucideIcon } from "lucide-react";
import {
  PlateElement,
  useReadOnly,
  useSelected,
  type PlateElementProps,
} from "platejs/react";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { cn } from "@/lib/utils";
import { pasteLabel, shorten, type MailNode, type PasteNode } from "./content";
import { chipToText, removeChip, selectChip } from "./editor";

function Chip({
  icon: Icon,
  label,
  title,
  content,
  onClick,
  ...props
}: PlateElementProps & {
  icon: LucideIcon;
  label: string;
  title?: string;
  content: ReactNode;
  onClick?: () => void;
}) {
  const selected = useSelected();
  const readOnly = useReadOnly();
  return (
    <PlateElement
      {...props}
      as="span"
      className={cn(
        "group/chip mx-0.5 inline-flex h-5 items-center gap-1 bg-ai-soft px-1 align-middle text-[13px] leading-5 font-medium whitespace-nowrap text-ai select-none",
        selected && "bg-ai text-ai-foreground",
      )}
      attributes={{
        ...props.attributes,
        title,
        // the caret stays where it is, a chip has no place for it
        onMouseDown: (e) => e.preventDefault(),
        onClick: (e) => {
          e.stopPropagation();
          onClick?.();
        },
      }}
    >
      {/* first, or input methods on macOS write in the wrong place (slate #3490) */}
      {props.children}
      <span className="relative inline-flex size-3.5 shrink-0 items-center justify-center">
        <Icon
          aria-hidden
          className={cn("size-3.5", !readOnly && "group-hover/chip:opacity-0")}
        />
        {!readOnly && (
          <button
            type="button"
            // Backspace does the same
            tabIndex={-1}
            aria-label={`Remove ${label}`}
            className="absolute inset-0 flex items-center justify-center opacity-0 group-hover/chip:opacity-100"
            onClick={(e) => {
              // the chip would select the one that takes its place
              e.stopPropagation();
              removeChip(props.editor, props.element);
            }}
          >
            <X aria-hidden className="size-3.5" />
          </button>
        )}
      </span>
      {content}
    </PlateElement>
  );
}

export function MailChip(props: PlateElementProps<MailNode>) {
  const { subject, from } = props.element;
  const label = shorten(subject);
  return (
    <Chip
      {...(props as PlateElementProps)}
      icon={Mail}
      label={label}
      title={from ? `${subject}, from ${from}` : subject}
      content={label}
      onClick={() => selectChip(props.editor, props.element)}
    />
  );
}

export function PasteChip(props: PlateElementProps<PasteNode>) {
  const { editor, element } = props;
  const label = pasteLabel(element.pasted);
  return (
    <Chip
      {...(props as PlateElementProps)}
      icon={ClipboardList}
      label={label}
      content={
        <Popover>
          <PopoverTrigger className="outline-none focus-visible:underline">
            {label}
          </PopoverTrigger>
          <PopoverContent
            side="top"
            align="start"
            aria-label={label}
            className="w-96 max-w-[calc(100vw-2rem)] gap-2 motion-reduce:animate-none!"
            // it is inside the chip for react, which would keep text from being selected
            onMouseDown={(e) => e.stopPropagation()}
            onCloseAutoFocus={(e) => {
              e.preventDefault();
              if (document.activeElement === document.body) editor.tf.focus();
            }}
          >
            <pre
              tabIndex={0}
              className="max-h-60 overflow-auto font-sans text-xs wrap-break-word whitespace-pre-wrap outline-none"
            >
              {element.pasted}
            </pre>
            <Button
              variant="outline"
              size="sm"
              className="self-start rounded-none"
              onClick={() => chipToText(editor, element, element.pasted)}
            >
              Insert as text
            </Button>
          </PopoverContent>
        </Popover>
      }
    />
  );
}
