import {
  useRef,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from "react";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { cn } from "@/lib/utils";

type PaneName = "list" | "chat";

const WIDTHS: Record<PaneName, { min: number; normal: number; max: number }> = {
  list: { min: 250, normal: 316, max: 480 },
  chat: { min: 372, normal: 400, max: 900 },
};

/** The pane that takes what the others leave is never smaller than this */
export const MIDDLE_MIN = 340;

/**
 * With mailboxes, list, mail and chat a window of the default size is a little too narrow. The list
 * gives way then, or the message box would be cut off.
 */
const LIST_FLOOR = 200;

const KEY_STEP = 16;

const usePaneWidths = create<Record<PaneName, number>>()(
  persist(() => ({ list: WIDTHS.list.normal, chat: WIDTHS.chat.normal }), {
    name: "pane-widths",
  }),
);

export const paneWidth = (name: PaneName, wanted: number, room: number) =>
  Math.round(
    Math.max(WIDTHS[name].min, Math.min(WIDTHS[name].max, room, wanted)),
  );

/** Which panes are visible. "full" is a chat that also takes the space of the middle. */
export function layoutOf(state: {
  listOpen: boolean;
  /** a mail or draft is open */
  panelOpen: boolean;
  chatOpen: boolean;
  chatFull: boolean;
}): { list: boolean; middle: boolean; chat: "hidden" | "beside" | "full" } {
  const beside = state.panelOpen && !state.chatFull;
  return {
    list: state.listOpen,
    middle: !state.chatOpen || beside,
    chat: !state.chatOpen ? "hidden" : beside ? "beside" : "full",
  };
}

/** What a pane can take without making the middle too small */
function roomOf(pane: HTMLElement) {
  const row = pane.parentElement!;
  const others = [
    ...row.querySelectorAll<HTMLElement>(":scope > [data-pane=fixed]"),
  ].filter((it) => it !== pane);
  return (
    row.clientWidth -
    others.reduce((sum, it) => sum + it.offsetWidth, 0) -
    MIDDLE_MIN
  );
}

/** A pane with a width the user can change. The list is left of the middle, the chat right of it. */
export function Pane({
  name,
  label,
  grow = false,
  className,
  children,
}: {
  name: PaneName;
  /** of the divider */
  label: string;
  /** takes all the space there is */
  grow?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const pane = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; width: number } | null>(null);
  const width = usePaneWidths((it) => it[name]);
  const { min, normal, max } = WIDTHS[name];
  const side = name === "list" ? 1 : -1;

  const resize = (wanted: number) => {
    if (!pane.current) return;
    usePaneWidths.setState({
      [name]: paneWidth(name, wanted, roomOf(pane.current)),
    });
  };
  // in a narrow window the pane is smaller than what is stored
  const shown = () => pane.current?.offsetWidth ?? width;

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    // captured, or the mail in its frame would swallow the movement
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { x: e.clientX, width: shown() };
  };
  const onPointerMove = (e: PointerEvent) => {
    if (!drag.current) return;
    resize(drag.current.width + side * (e.clientX - drag.current.x));
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    resize(shown() + side * step * KEY_STEP);
  };

  return (
    <div
      ref={pane}
      data-pane={grow ? "grow" : "fixed"}
      className={cn("relative flex min-h-0", className)}
      style={
        grow
          ? { flex: "1 1 0", minWidth: MIDDLE_MIN }
          : {
              flex: `0 1 ${width}px`,
              minWidth: name === "list" ? LIST_FLOOR : min,
            }
      }
    >
      {children}
      {!grow && (
        <div
          role="separator"
          tabIndex={0}
          aria-orientation="vertical"
          aria-label={label}
          aria-valuenow={width}
          aria-valuemin={min}
          aria-valuemax={max}
          className={cn(
            "absolute inset-y-0 z-20 w-[9px] cursor-col-resize touch-none outline-none select-none",
            "after:absolute after:inset-y-0 after:left-1 after:w-px hover:after:bg-ai-dot focus-visible:after:w-0.5 focus-visible:after:bg-ai-dot active:after:bg-ai-dot",
            // centered on the border of the pane
            name === "list" ? "-right-[5px]" : "-left-[5px]",
          )}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onLostPointerCapture={() => {
            drag.current = null;
          }}
          // keeps text from being selected on the way
          onMouseDown={(e) => e.preventDefault()}
          onDoubleClick={() => resize(normal)}
          onKeyDown={onKeyDown}
        />
      )}
    </div>
  );
}
