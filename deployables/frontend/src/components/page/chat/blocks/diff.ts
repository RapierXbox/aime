export type Piece = { kind: "same" | "del" | "ins"; text: string };

/** Above this only the changed middle is shown as a whole */
const MAX_CELLS = 4_000_000;

type Step = { kind: Piece["kind"]; token: string };

/** The longest common subsequence, as a walk through both */
function walk(a: string[], b: string[]): Step[] {
  const del = (token: string): Step => ({ kind: "del", token });
  const ins = (token: string): Step => ({ kind: "ins", token });
  if (a.length * b.length > MAX_CELLS) return [...a.map(del), ...b.map(ins)];

  const width = b.length + 1;
  const common = new Uint32Array((a.length + 1) * width);
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--)
      common[i * width + j] =
        a[i] === b[j]
          ? common[(i + 1) * width + j + 1] + 1
          : Math.max(common[(i + 1) * width + j], common[i * width + j + 1]);

  const steps: Step[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) {
      steps.push({ kind: "same", token: a[i] });
      i++;
      j++;
    } else if (common[(i + 1) * width + j] >= common[i * width + j + 1])
      steps.push(del(a[i++]));
    else steps.push(ins(b[j++]));
  }
  return [...steps, ...a.slice(i).map(del), ...b.slice(j).map(ins)];
}

/** What changed, word by word. Changes with only a space between them are read as one. */
export function diffWords(before: string, after: string): Piece[] {
  const a = before.match(/\s+|\S+/g) ?? [];
  const b = after.match(/\s+|\S+/g) ?? [];
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let end = 0;
  while (
    end < Math.min(a.length, b.length) - start &&
    a[a.length - 1 - end] === b[b.length - 1 - end]
  )
    end++;

  const pieces: Piece[] = [];
  const add = (kind: Piece["kind"], text: string) => {
    if (text === "") return;
    const last = pieces.at(-1);
    if (last?.kind === kind) last.text += text;
    else pieces.push({ kind, text });
  };
  let del = "";
  let ins = "";
  let space = "";
  const flush = () => {
    add("del", del);
    add("ins", ins);
    add("same", space);
    del = ins = space = "";
  };

  add("same", a.slice(0, start).join(""));
  for (const { kind, token } of walk(
    a.slice(start, a.length - end),
    b.slice(start, b.length - end),
  )) {
    if (kind === "same") {
      if (token.trim() === "" && (del || ins)) space += token;
      else {
        flush();
        add("same", token);
      }
      continue;
    }
    del += space;
    ins += space;
    space = "";
    if (kind === "del") del += token;
    else ins += token;
  }
  flush();
  add("same", a.slice(a.length - end).join(""));
  return pieces;
}
