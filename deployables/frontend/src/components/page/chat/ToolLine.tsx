import type { ReactNode } from "react";
import { Ban, CircleAlert, type LucideIcon } from "lucide-react";
import type { ToolCall } from "@/bindings";
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceDescription,
  TraceIcon,
  TraceLine,
  TraceTitle,
} from "@/components/ui/trace";
import Approval from "./blocks/Approval";
import Block from "./blocks/Block";
import { useChatView } from "./blocks/context";
import { phraseOf } from "./blocks/phrases";

const lower = (text: string) => text.charAt(0).toLowerCase() + text.slice(1);

/** A line that is a sentence of its own, so it wraps instead of being cut */
const Sentence = ({
  icon: Icon,
  status,
  children,
}: {
  icon: LucideIcon;
  status?: "error";
  children: ReactNode;
}) => (
  <TraceLine status={status} className="items-start text-xs">
    <TraceIcon>
      <Icon className="size-3.5" />
    </TraceIcon>
    <span className="min-w-0 wrap-anywhere">{children}</span>
  </TraceLine>
);

/** One call: a line that says what happens, or the block it made */
export default function ToolLine({
  seq,
  call,
}: {
  /** of the message */
  seq: number;
  call: ToolCall;
}) {
  const { working } = useChatView();
  const { state, view } = call;
  const { icon: Icon, doing, done } = phraseOf(call);

  switch (state.type) {
    case "NeedsApproval":
      return <Approval seq={seq} call={call} reason={state.reason} />;
    case "Denied":
      return (
        <Trace>
          <Sentence icon={Ban}>Denied: {lower(doing)}</Sentence>
        </Trace>
      );
    case "Failed":
      return (
        <Trace>
          <Sentence icon={CircleAlert} status="error">
            {doing} failed: {state.message}
          </Sentence>
        </Trace>
      );
    case "Writing":
    case "Pending":
    case "Approved":
    case "Running":
      return (
        <Trace>
          <TraceLine
            // after a stop it waits until the chat goes on
            status={working ? "running" : "pending"}
            className="text-xs"
          >
            <TraceIcon>
              <Icon className="size-3.5" />
            </TraceIcon>
            <TraceTitle>{doing}</TraceTitle>
            {!working && <TraceDescription>not done</TraceDescription>}
          </TraceLine>
        </Trace>
      );
    case "Done": {
      const line = (
        <TraceLine className="text-xs">
          <TraceIcon>
            <Icon className="size-3.5" />
          </TraceIcon>
          <TraceTitle>{done}</TraceTitle>
        </TraceLine>
      );
      if (!view) return <Trace>{line}</Trace>;
      switch (view.type) {
        case "Listed":
          return <Trace>{line}</Trace>;
        case "Read":
        case "MarkRead":
        case "Send":
          return (
            <Trace>
              <TraceCollapsible>
                <TraceCollapsibleTrigger>{line}</TraceCollapsibleTrigger>
                <TraceCollapsibleContent>
                  <Block seq={seq} callId={call.id} view={view} />
                </TraceCollapsibleContent>
              </TraceCollapsible>
            </Trace>
          );
        default:
          return <Block seq={seq} callId={call.id} view={view} />;
      }
    }
  }
}
