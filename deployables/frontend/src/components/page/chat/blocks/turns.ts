import type { ChatMessage } from "@/bindings";

type Answer = {
  type: "Answer";
  key: string;
  steps: ChatMessage[];
  /** the directions the user picked after it */
  picked: string[];
};
type Turn = { type: "User"; key: string; message: ChatMessage } | Answer;

const pickedIn = (message: ChatMessage) =>
  message.parts.flatMap((it) => (it.type === "Picked" ? [it.text] : []));

/** An answer is named after what it answers, so it can be there before its first step */
const answerTo = (seq: number, steps: ChatMessage[]): Answer => ({
  type: "Answer",
  key: `answer-${seq}`,
  steps,
  picked: [],
});

/** All steps up to the next message of the user are one answer */
export function turnsOf(messages: ChatMessage[], working: boolean): Turn[] {
  const turns: Turn[] = [];
  for (const message of messages) {
    const last = turns.at(-1);
    if (message.role === "User") {
      if (last?.type === "Answer") last.picked = pickedIn(message);
      turns.push({ type: "User", key: `user-${message.seq}`, message });
    } else if (last?.type === "Answer") last.steps.push(message);
    else turns.push(answerTo(last?.message.seq ?? -1, [message]));
  }
  const last = turns.at(-1);
  return working && last?.type === "User"
    ? [...turns, answerTo(last.message.seq, [])]
    : turns;
}
