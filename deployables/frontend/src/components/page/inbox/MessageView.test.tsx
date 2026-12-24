import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { EmailBodyFrame } from "./MessageView";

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
});
