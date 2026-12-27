import {
  Component,
  createElement,
  useMemo,
  type JSX,
  type ReactNode,
} from "react";
import { harden } from "rehype-harden";
import {
  defaultRehypePlugins,
  defaultRemarkPlugins,
  Streamdown,
  type ExtraProps,
  type StreamdownProps,
} from "streamdown/core";
import CopyButton from "@/components/CopyButton";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import {
  rehypeCitations,
  withoutCitations,
  withoutHalf,
  type Node,
} from "./blocks/citations";
import { useAnswerView, useChatView } from "./blocks/context";
import { dateOf, senderOf, subjectOf } from "./blocks/mailText";

/** Where a link really leads, null for everything that is not a whole address */
function linkTarget(href: unknown) {
  if (typeof href !== "string" || !/^\s*(https?|mailto):/i.test(href))
    return null;
  try {
    return new URL(href.trim()).href;
  } catch {
    return null;
  }
}

/** Never leads anywhere, the text of a link says nothing about its target */
function Link({
  href,
  children,
}: ExtraProps & { href?: unknown; children?: ReactNode }) {
  const url = linkTarget(href);
  if (url === null) return <span>{children}</span>;
  return (
    <Popover>
      <PopoverTrigger className="cursor-pointer text-left wrap-anywhere text-ai underline underline-offset-3 hover:decoration-2 focus-visible:outline-2 focus-visible:outline-ai-dot">
        {children}
      </PopoverTrigger>
      <PopoverContent
        align="start"
        className="w-auto max-w-80 flex-row items-start gap-2 p-2 text-xs"
      >
        <span className="max-h-24 min-w-0 overflow-y-auto break-all select-all">
          {url}
        </span>
        <CopyButton text={url} />
      </PopoverContent>
    </Popover>
  );
}

function Citation({ "data-mail": n }: ExtraProps & { "data-mail"?: string }) {
  const { mails, openMail } = useChatView();
  const number = useAnswerView().numbers.get(Number(n));
  const mail = mails[Number(n)];
  if (!mail || number === undefined) return null;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-label={`Mail ${number}: ${subjectOf(mail)}`}
          className="ml-0.5 inline-flex h-[15px] min-w-[15px] cursor-pointer items-center justify-center bg-ai-soft px-0.5 align-[1px] text-[10.5px] leading-none font-semibold text-ai hover:bg-ai hover:text-ai-foreground focus-visible:outline-2 focus-visible:outline-ai-dot"
          onClick={() => openMail(mail)}
        >
          {number}
        </button>
      </TooltipTrigger>
      <TooltipContent className="flex-col items-start gap-0.5 rounded-none">
        <span className="font-medium">{subjectOf(mail)}</span>
        <span>{[senderOf(mail), dateOf(mail)].filter(Boolean).join(", ")}</span>
      </TooltipContent>
    </Tooltip>
  );
}

const plain = (tag: keyof JSX.IntrinsicElements, styles: string) =>
  function Plain(props: ExtraProps) {
    return createElement(tag, { ...props, node: undefined, className: styles });
  };

const HEADING = "mt-4 mb-1.5 font-heading font-medium leading-snug";
const CELL = "border border-border px-2 py-1 align-top";

const components: StreamdownProps["components"] = {
  p: plain("p", "text-pretty"),
  ul: plain("ul", "list-disc space-y-1 pl-5"),
  ol: ({ node, start = 1, children }) => {
    const count =
      node?.children.filter(
        (child) => child.type === "element" && child.tagName === "li",
      ).length ?? 1;
    const digits = String(Number(start) + count - 1).length;
    return (
      <ol
        start={start}
        className="list-decimal space-y-1"
        style={{ paddingInlineStart: `${digits + 1.5}ch` }}
      >
        {children}
      </ol>
    );
  },
  li: plain("li", "marker:text-muted-foreground has-[>input]:list-none"),
  h1: plain("h1", `${HEADING} text-base`),
  h2: plain("h2", `${HEADING} text-base`),
  h3: plain("h3", `${HEADING} text-sm`),
  h4: plain("h4", `${HEADING} text-sm`),
  h5: plain("h5", `${HEADING} text-sm`),
  h6: plain("h6", `${HEADING} text-sm`),
  blockquote: plain(
    "blockquote",
    "border-l-2 border-border pl-3 text-muted-foreground",
  ),
  table: ({ children }) => (
    <div className="overflow-x-auto">
      <table className="border-collapse text-xs">{children}</table>
    </div>
  ),
  thead: plain("thead", "bg-muted"),
  tbody: plain("tbody", ""),
  tr: plain("tr", ""),
  th: plain("th", `${CELL} text-left font-medium`),
  td: plain("td", CELL),
  pre: plain(
    "pre",
    "overflow-x-auto border border-border bg-muted p-2.5 text-xs leading-relaxed",
  ),
  code: plain(
    "code",
    "bg-muted px-1 py-0.5 font-mono text-[0.9em] wrap-anywhere in-[pre]:p-0 in-[pre]:whitespace-pre",
  ),
  hr: plain("hr", "border-border"),
  strong: plain("strong", "font-semibold"),
  a: Link,
  cite: Citation,
  // the second lock, nothing gets here past the hardening
  img: () => null,
};

const MAX_DEPTH = 60;

const textIn = ({ value, children = [] }: Node): string =>
  value ?? children.map(textIn).join("");

function flatten(node: Node, depth = 0) {
  if (depth === MAX_DEPTH)
    node.children = [{ type: "text", value: textIn(node) }];
  else node.children?.forEach((child) => flatten(child, depth + 1));
}

/** Quotes in quotes, a thousand deep, crash the web view of Windows, and nothing could catch that */
const rehypeFlat = () => (tree: Node) => flatten(tree);

const rehypePlugins: StreamdownProps["rehypePlugins"] = [
  // the prop replaces the defaults, so this has to stay first
  defaultRehypePlugins.sanitize,
  [
    harden,
    {
      defaultOrigin: "https://aime.invalid",
      allowedImagePrefixes: [],
      allowDataImages: false,
      allowedLinkPrefixes: ["*"],
      linkBlockPolicy: "text-only",
      imageBlockPolicy: "text-only",
    },
  ],
  rehypeFlat,
  rehypeCitations,
];

/** "[m3]: Offer" at the start of a line would be read as the target of a link and vanish */
function noDefinitions(this: { data: () => object }) {
  const data = this.data() as { micromarkExtensions?: unknown[] };
  (data.micromarkExtensions ??= []).push({
    disable: { null: ["definition"] },
  });
}

const remarkPlugins: StreamdownProps["remarkPlugins"] = [
  ...Object.values(defaultRemarkPlugins),
  noDefinitions,
];

const FADE = { animation: "fadeIn", duration: 150, sep: "word" } as const;

/** What is nested even deeper is too much for the parser. The chat has to open anyway. */
class PlainOnError extends Component<
  { text: string; children: ReactNode },
  { failed: boolean }
> {
  state = { failed: false };

  static getDerivedStateFromError = () => ({ failed: true });

  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <p className="text-sm leading-[1.7] wrap-anywhere whitespace-pre-wrap">
        {withoutCitations(this.props.text)}
      </p>
    );
  }
}

/** Text of a model. It can repeat what an attacker wrote in a mail, so nothing in it loads or navigates. */
export default function Markdown({
  text,
  streaming,
}: {
  text: string;
  streaming: boolean;
}) {
  // Markdown reads a reply like "20." as an empty ordered list.
  const shown = useMemo(
    () => withoutHalf(text).replace(/^\s*(\d{1,9})([.)])\s*$/, "$1\\$2"),
    [text],
  );
  return (
    <PlainOnError text={shown}>
      <Streamdown
        className="space-y-2.5 text-sm leading-[1.7] wrap-break-word"
        components={components}
        rehypePlugins={rehypePlugins}
        remarkPlugins={remarkPlugins}
        controls={false}
        animated={FADE}
        isAnimating={streaming}
      >
        {shown}
      </Streamdown>
    </PlainOnError>
  );
}
