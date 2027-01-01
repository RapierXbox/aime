import CopyButton from "@/components/CopyButton";

/** An address or command for somewhere else, the app neither opens nor runs it */
export default function CopyText({ text }: { text: string }) {
  return (
    <span className="inline-flex max-w-full items-center border border-border">
      <code className="min-w-0 px-2 py-1 font-mono text-xs break-all select-all">
        {text}
      </code>
      <CopyButton text={text} />
    </span>
  );
}
