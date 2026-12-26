import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { EmailBodyFrame } from "./MessageView";
import { useTrustedSenders } from "@/lib/trustedSenders";

const srcdocOf = (html: string) =>
  render(<EmailBodyFrame html={html} />)
    .container.querySelector("iframe")!
    .getAttribute("srcdoc")!;

const parse = (html: string) =>
  new DOMParser().parseFromString(srcdocOf(html), "text/html");

describe("EmailBodyFrame", () => {
  afterEach(cleanup);

  it("keeps <body> attributes so mail can switch its own dark mode", () => {
    const srcdoc = srcdocOf(
      '<html><body class="sc-darkmode" bgcolor="#F6F8FA"><p>x</p></body></html>',
    );
    expect(srcdoc).toMatch(/<body[^>]*class="sc-darkmode"/);
  });

  it("blocks remote content until the images are asked for", () => {
    const { container } = render(
      <EmailBodyFrame html='<img src="https://tracker.example/pixel.gif">' />,
    );
    const policy = () =>
      new DOMParser()
        .parseFromString(
          container.querySelector("iframe")!.getAttribute("srcdoc")!,
          "text/html",
        )
        .head.querySelector("meta[http-equiv]")!
        .getAttribute("content")!;

    expect(policy()).toContain("default-src 'none'");
    expect(policy()).toMatch(/img-src data:$/);

    fireEvent.click(screen.getByRole("button", { name: "Load images" }));
    expect(policy()).toMatch(/img-src data: https: http:$/);
    expect(screen.queryByRole("button", { name: "Load images" })).toBeNull();
  });

  it("loads images for a trusted address only, not for a lookalike name", () => {
    const html = '<img src="https://tracker.example/pixel.gif">';
    useTrustedSenders.getState().trust("noreply@pay.example");

    render(<EmailBodyFrame html={html} from="Shop <NoReply@Pay.example>" />);
    expect(screen.queryByRole("button", { name: "Load images" })).toBeNull();
    cleanup();

    render(<EmailBodyFrame html={html} from="other@pay.example" />);
    expect(screen.getByRole("button", { name: "Load images" })).toBeDefined();
    cleanup();

    render(<EmailBodyFrame html={html} from='"noreply@pay.example" <a@evil.example>' />);
    expect(screen.getByRole("button", { name: "Load images" })).toBeDefined();
  });

  it("offers no image button for mail without remote images", () => {
    render(
      <EmailBodyFrame html='<p><a href="https://example.com">x</a></p>' />,
    );
    expect(screen.queryByRole("button", { name: "Load images" })).toBeNull();
  });

  it("strips every kind of link but keeps the target readable", () => {
    const doc = parse(
      '<a href="https://a.example/">a</a>' +
        '<svg><a href="https://svg.example/"><text>s</text></a></svg>' +
        '<map name="m"><area href="https://area.example/"></map>' +
        '<a href="javascript:alert(1)">j</a>' +
        '<span data-href="https://fake.example/">f</span>',
    );
    expect(doc.querySelectorAll("[href]")).toHaveLength(0);
    expect(
      [...doc.querySelectorAll("[data-href]")].map((n) =>
        n.getAttribute("data-href"),
      ),
    ).toEqual([
      "https://a.example/",
      "https://svg.example/",
      "https://area.example/",
    ]);
  });

  it("removes everything that could run, navigate or load on its own", () => {
    const doc = parse(
      '<meta http-equiv="refresh" content="0;url=https://e.example/">' +
        '<base href="https://e.example/">' +
        '<link rel="dns-prefetch" href="//e.example">' +
        '<link rel="prefetch" href="https://e.example/x">' +
        '<link rel="stylesheet" href="https://e.example/x.css">' +
        "<script>alert(1)</script>" +
        '<img src="x" onerror="alert(1)">' +
        '<svg onload="alert(1)"><use href="https://e.example/x.svg#a"/><set attributeName="href" to="javascript:alert(1)"/></svg>' +
        '<iframe src="https://e.example/"></iframe>' +
        '<object data="https://e.example/"></object>' +
        '<embed src="https://e.example/">' +
        '<math><mtext href="https://math.example/">m</mtext></math>',
    );
    expect(
      doc.querySelectorAll(
        "base, link, script, iframe, object, embed, use, set, [href], [onerror], [onload]",
      ),
    ).toHaveLength(0);
    // only our own policy and referrer
    expect(doc.querySelectorAll("meta")).toHaveLength(2);
  });

  it("keeps references inside the document and svg images", () => {
    const doc = parse(
      '<svg><linearGradient href="#base"></linearGradient><image href="data:image/png;base64,AA=="/></svg>',
    );
    expect(doc.querySelectorAll("[href]")).toHaveLength(2);
  });

  it("shows the target as the browser would request it", () => {
    const doc = parse(
      '<a href="https://p\u{430}ypal.com/\u{202e}gpj.exe" title="https://good.example"><span title="https://good.example">good.example</span></a>',
    );
    const link = doc.querySelector("a")!;
    expect(link.getAttribute("data-href")).toBe(
      "https://xn--pypal-4ve.com/%E2%80%AEgpj.exe",
    );
    expect(link.getAttribute("title")).toBe(link.getAttribute("data-href"));
    expect(doc.querySelector("span")!.hasAttribute("title")).toBe(false);
  });

  it.each([
    '<video poster="https://t.example/p.jpg"></video>',
    '<svg><image href="https://t.example/p.png"/></svg>',
    '<div style="background:url(&quot;https://t.example/p.png&quot;)">x</div>',
    "<style>body{background:url(https://t.example/p.png)}</style><p>x</p>",
    '<table background="//t.example/p.png"><tr><td>x</td></tr></table>',
    '<picture><source srcset="https://t.example/p.png 1x"><img></picture>',
  ])("offers the image button for %s", (html) => {
    render(<EmailBodyFrame html={html} />);
    expect(screen.getByRole("button", { name: "Load images" })).toBeDefined();
  });
});
