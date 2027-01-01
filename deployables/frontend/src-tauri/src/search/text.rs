//! What the search sends of a mail: sender, subject and the start of its own text, without html,
//! links, signature and quoted history. [`readable`] is the longer text for a chat.

use dom_query::Document;

/// The embedding model reads 512 tokens, that is about this much text. More would be sent for nothing.
const MAX_CHARS: usize = 2000;
/// A plain text part below this often only says that the mail needs an html viewer
const SHORT_PART: usize = 100;
/// Longer words are encoded data or tracking ids
const MAX_WORD: usize = 60;

#[derive(Debug, Default, Clone)]
pub struct MailText {
    pub subject: Option<String>,
    pub from_addr: Option<String>,
    pub plain: Option<String>,
    pub html: Option<String>,
}

impl MailText {
    /// `None` if the mail has neither a subject nor text
    pub fn document(&self) -> Option<String> {
        let subject = self.subject.as_deref().unwrap_or_default();
        // the forwarded mail is the content here, a reply only repeats what is its own mail already
        let forward = is_forward(subject);

        let mut body = own_text(self.plain.as_deref().unwrap_or_default(), forward);
        if body.len() < SHORT_PART {
            if let Some(html) = &self.html {
                let from_html = own_text(&html_to_text(html, forward), forward);
                if from_html.len() > body.len() {
                    body = from_html;
                }
            }
        }

        let subject = clean_line(subject);
        if subject.is_empty() && body.is_empty() {
            return None;
        }
        let sender = clean_line(sender_name(self.from_addr.as_deref().unwrap_or_default()));
        let parts = [subject, sender, body];
        let parts: Vec<_> = parts.iter().filter(|it| !it.is_empty()).collect();
        Some(first_chars(
            &parts
                .iter()
                .map(|it| it.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            MAX_CHARS,
        ))
    }
}

/// What a person would read of a mail, line by line. Quoted history is only cut from a reply, where the
/// mails before it can be read themselves. The second value tells if something was cut.
pub fn readable(mail: &MailText) -> (String, bool) {
    let reply = is_reply(mail.subject.as_deref().unwrap_or_default());
    let plain = mail.plain.as_deref().unwrap_or_default();
    let from_html;
    let text = match &mail.html {
        Some(html) if plain.trim().len() < SHORT_PART => {
            from_html = lines_of(html, reply);
            // some mails have nothing but the hint to use another program
            if from_html.trim().len() > plain.trim().len() {
                &from_html
            } else {
                plain
            }
        }
        _ => plain,
    };
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            line.chars()
                .filter(|&c| !is_invisible(c))
                .collect::<String>()
        })
        .map(|line| line.trim().to_owned())
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let last_quote = lines.iter().rposition(|it| it.starts_with('>'));

    let mut result = String::new();
    let (mut at, mut cut) = (0, false);
    while at < lines.len() {
        let line = lines[at];
        if reply && line.starts_with('>') {
            cut = true;
        } else if reply && !line.is_empty() && starts_history(&lines[at..]) {
            cut = true;
            match attribution(&lines[at..]) {
                // the answer can be below or between the quotes, if it is clear what is quoted
                Some(length) if last_quote > Some(at) => at += length - 1,
                _ => break,
            }
        // at most one empty line in a row
        } else if !line.is_empty() || !(result.is_empty() || result.ends_with("\n\n")) {
            result.push_str(line);
            result.push('\n');
        }
        at += 1;
    }
    (result.trim_end().to_owned(), cut)
}

pub fn first_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn is_forward(subject: &str) -> bool {
    let subject = subject.trim_start().to_lowercase();
    ["fwd:", "fw:", "wg:"]
        .iter()
        .any(|it| subject.starts_with(it))
}

/// As the mail programs of some languages write it
fn is_reply(subject: &str) -> bool {
    let subject = subject.trim_start().to_lowercase();
    [
        "re:", "aw:", "antw:", "sv:", "vs:", "odp:", "rif:", "res:", "ynt:",
    ]
    .iter()
    .any(|it| subject.starts_with(it))
}

/// `"Name" <a@b>` | `Name <a@b>` | `a@b`
fn sender_name(from_addr: &str) -> &str {
    let name = from_addr.split('<').next().unwrap_or_default();
    match name.trim().trim_matches('"') {
        "" => from_addr.trim_matches(['<', '>', ' ']),
        name => name,
    }
}

fn html_to_text(html: &str, forward: bool) -> String {
    let document = Document::from(html);
    document.select("head, style, script, title").remove();
    if !forward {
        document.select("blockquote, .yahoo_quoted").remove();
    }
    document.formatted_text().to_string()
}

/// The text of html with its lines, and a ">" for each quote of a reply. A single pass, a hostile mail can
/// keep a real parser busy for hours.
fn lines_of(html: &str, reply: bool) -> String {
    let lower = html.to_ascii_lowercase();
    let mut text = String::new();
    let (mut at, mut quotes, mut pre) = (0, 0_usize, false);
    // open boxes in the quote. It ends with the one around it, also if nobody closed it
    let mut inner = 0_usize;
    while at < html.len() {
        let tag = html[at..].find('<').map_or(html.len(), |it| at + it);
        if quotes == 0 {
            for c in html[at..tag].chars() {
                match c.is_ascii_whitespace() && !pre {
                    true if text.ends_with([' ', '\n']) => {}
                    true => text.push(' '),
                    false => text.push(c),
                }
            }
        }
        let rest = &lower[tag..];
        let closes = rest.starts_with("</");
        let name = rest.get(1 + usize::from(closes)..).unwrap_or_default();
        let name = &name[..name
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(name.len())];
        let length = match rest.strip_prefix("<!--") {
            Some(_) => rest[2..].find("-->").map(|it| it + 5),
            None if name.starts_with(|c: char| c.is_ascii_alphabetic()) => tag_length(rest),
            None if closes || rest.starts_with("<!") || rest.starts_with("<?") => {
                rest.find('>').map(|it| it + 1)
            }
            // just a character
            None => {
                if quotes == 0 && !rest.is_empty() {
                    text.push_str("&lt;");
                }
                at = tag + 1;
                continue;
            }
        };
        let Some(length) = length else { break };
        at = tag + length;
        match name {
            // in a drawing
            "title" if rest[..length].ends_with("/>") => {}
            "style" | "script" | "title" if !closes => {
                match lower[at..].find(&format!("</{name}")) {
                    Some(end) => at += end,
                    None => break,
                }
            }
            "blockquote" if reply => {
                if !closes && quotes == 0 {
                    text.push_str("\n>\n");
                    inner = 0;
                }
                quotes = match closes {
                    true => quotes.saturating_sub(1),
                    false => quotes + 1,
                }
            }
            // everything below is the history
            "div" if reply && rest[..length].contains("yahoo_quoted") => {
                text.push_str("\n>");
                break;
            }
            "div" | "table" if quotes > 0 => match (closes, inner) {
                (false, _) => inner += 1,
                (true, 0) => quotes = 0,
                (true, _) => inner -= 1,
            },
            "pre" => pre = !closes,
            _ => {}
        }
        match name {
            _ if quotes > 0 => {}
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "table" | "pre"
            | "blockquote" => text.push_str("\n\n"),
            "br" => text.push('\n'),
            "div" | "tr" | "li" | "hr" | "dt" | "dd" | "section" | "article" | "header"
            | "footer" | "main" | "aside" | "nav" | "address" | "center" | "figcaption"
                if !text.ends_with('\n') =>
            {
                text.push('\n')
            }
            "td" | "th" => text.push(' '),
            _ => {}
        }
    }
    // without any tag left, the parser only has to know the entities
    Document::from(text).text().to_string()
}

/// Up to its ">", which can also be part of a quoted value. `None` if the tag never ends.
fn tag_length(html: &str) -> Option<usize> {
    let (mut quote, mut last) = (None, b' ');
    for (i, &c) in html.as_bytes().iter().enumerate() {
        match (quote, c) {
            (Some(it), _) if it == c => quote = None,
            (Some(_), _) => {}
            (None, b'>') => return Some(i + 1),
            (None, b'"' | b'\'') if last == b'=' => quote = Some(c),
            _ => {}
        }
        if !c.is_ascii_whitespace() {
            last = c;
        }
    }
    None
}

fn own_text(text: &str, forward: bool) -> String {
    let mut lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('>'))
        .collect();
    // what is forwarded comes after the signature and looks like history
    if !forward {
        let end = (0..lines.len()).find(|&i| lines[i] == "--" || starts_history(&lines[i..]));
        lines.truncate(end.unwrap_or(lines.len()));
    }

    let lines: Vec<String> = lines.into_iter().map(clean_line).collect();
    lines.join(" ").trim().to_owned()
}

/// The line that mail programs put above the mail that is answered, in english and german
fn starts_history(lines: &[&str]) -> bool {
    let line = lines[0].to_lowercase();
    if line.starts_with("--")
        && (line.contains("original message") || line.contains("ursprüngliche nachricht"))
    {
        return true;
    }
    // From: / Sent: / To: of outlook
    if line.starts_with("from:") || line.starts_with("von:") {
        return lines.iter().skip(1).take(3).any(|it| {
            let it = it.to_lowercase();
            ["sent:", "gesendet:", "date:", "datum:"]
                .iter()
                .any(|key| it.starts_with(key))
        });
    }
    attribution(lines).is_some()
}

/// How many lines "On 1 Jan 2026, Name <a@b> wrote:" takes, it is wrapped to a few when it is long
fn attribution(lines: &[&str]) -> Option<usize> {
    let line = lines[0].to_lowercase();
    if !line.starts_with("on ") && !line.starts_with("am ") {
        return None;
    }
    (1..=lines.len().min(3)).find(|&length| {
        let start = lines[..length].join(" ").to_lowercase();
        [" wrote:", " schrieb"].iter().any(|verb| {
            start.find(verb).is_some_and(|at| {
                start[at..].contains(':') && start[..at].contains(|c: char| c.is_ascii_digit())
            })
        })
    })
}

/// Single spaces and no links, encoded data or invisible characters
fn clean_line(line: &str) -> String {
    let visible: String = line.chars().filter(|&c| !is_invisible(c)).collect();
    visible
        .split_whitespace()
        .filter(|word| {
            !word.contains("://")
                && !word.contains("www.")
                && !(word.len() > MAX_WORD && word.is_ascii())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Newsletters fill the preview of the mail list with these
pub fn is_invisible(c: char) -> bool {
    (c.is_control() && !c.is_whitespace())
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff0}'..='\u{fffc}')
        // these can hide a whole text or turn the order of the letters around
        || matches!(c, '\u{61c}' | '\u{202a}'..='\u{202e}' | '\u{fe00}'..='\u{fe0d}' | '\u{e0000}'..='\u{e0fff}')
        // letters without a shape
        || matches!(c, '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(subject: &str, body: &str) -> String {
        MailText {
            subject: Some(subject.into()),
            plain: Some(body.into()),
            ..Default::default()
        }
        .document()
        .unwrap()
    }

    fn html(subject: &str, body: &str) -> String {
        MailText {
            subject: Some(subject.into()),
            html: Some(body.into()),
            ..Default::default()
        }
        .document()
        .unwrap()
    }

    #[test]
    fn sender_subject_and_text() {
        let mail = MailText {
            subject: Some("Invoice  4711".into()),
            from_addr: Some(r#""Jane Doe" <jane@example.com>"#.into()),
            plain: Some("Hi,\r\n\r\nplease pay\u{200b} by  Friday.\r\n".into()),
            html: None,
        };
        assert_eq!(
            mail.document().unwrap(),
            "Invoice 4711\nJane Doe\nHi, please pay by Friday."
        );
        assert_eq!(sender_name("<a@b.c>"), "a@b.c");
        assert_eq!(sender_name("a@b.c"), "a@b.c");
    }

    #[test]
    fn a_mail_without_text_is_left_out() {
        let mail = MailText {
            from_addr: Some("a@b.c".into()),
            html: Some("<p><img src='https://example.com/x.png'></p>".into()),
            ..Default::default()
        };
        assert_eq!(mail.document(), None);
    }

    #[test]
    fn quoted_history_and_signature_are_cut() {
        for history in [
            "On Mon, 5 Jan 2026 at 10:00, Bob <bob@example.com> wrote:\n> old text",
            "On Mon, 5 Jan 2026 at 10:00, A Very Long Name\n<bob@example.com>\nwrote:\n\n> old text",
            "Am Mo., 5. Jan. 2026 um 10:00 Uhr schrieb Bob <bob@example.com>:\n\n> old text",
            "Am 05.01.26 um 10:00 schrieb Bob:\nold text",
            "-----Original Message-----\nFrom: Bob\nold text",
            "-----Ursprüngliche Nachricht-----\nVon: Bob\nold text",
            "From: Bob <bob@example.com>\nSent: Monday, 5 January 2026 10:00\nTo: Me\n\nold text",
            "Von: Bob\nGesendet: Montag, 5. Januar 2026\nold text",
            "-- \nJane Doe\nold text",
        ] {
            assert_eq!(plain("Re: plan", &format!("new text\n\n{history}")), "Re: plan\nnew text");
        }
    }

    #[test]
    fn ordinary_sentences_are_not_history() {
        for text in [
            "On Monday we wrote: a new plan",
            "Am Montag schrieb er mir einen Brief",
            "From: Berlin To: Hamburg",
            "On 3 May I wrote a letter",
        ] {
            assert_eq!(plain("s", text), format!("s\n{text}"));
        }
    }

    #[test]
    fn a_forward_keeps_the_forwarded_mail() {
        let body = "fyi\n-- \nJane\n---------- Forwarded message ---------\nFrom: Bob <bob@example.com>\nDate: Mon, 5 Jan 2026\n\nthe flight is at nine";
        assert!(plain("Fwd: flight", body).ends_with("the flight is at nine"));
        let body = "<p>fyi</p><blockquote type=cite>the flight is at nine</blockquote>";
        assert_eq!(
            html("WG: flight", body),
            "WG: flight\nfyi the flight is at nine"
        );
    }

    #[test]
    fn html_becomes_text() {
        let body = r#"<html><head><title>t</title><style>p{color:red}</style></head><body>
            <script>alert(1)</script><table><tr><td>Total</td><td>12&nbsp;&euro;</td></tr></table>
            <p>Thank you &amp; <b>bye</b></p><a href="https://example.com/track?id=1">Open</a>
            <div class="gmail_quote"><div class="gmail_attr">On Mon, 5 Jan 2026 at 10:00, Bob &lt;<a href="mailto:bob@example.com">bob@example.com</a>&gt; wrote:<br></div>
            <blockquote class="gmail_quote">old text</blockquote></div></body></html>"#;
        assert_eq!(
            html("Re: order", body),
            "Re: order\nTotal 12 € Thank you & bye Open"
        );
    }

    #[test]
    fn html_replaces_an_empty_plain_part() {
        let mail = |plain: String| MailText {
            subject: Some("s".into()),
            plain: Some(plain),
            html: Some(
                "<p>The meeting moves to Thursday, please bring the signed contract</p>".into(),
            ),
            ..Default::default()
        };
        let text = mail("Please view in a browser".into()).document().unwrap();
        assert!(text.contains("meeting"));
        let text = mail("real text ".repeat(20)).document().unwrap();
        assert!(!text.contains("meeting"));
    }

    #[test]
    fn links_and_encoded_data_are_dropped() {
        let token = "A1".repeat(40);
        let body = format!(
            "Reset it here: https://example.com/reset?token=secret <http://x.y/z> <www.x.y/z> {token} soon"
        );
        assert_eq!(plain("s", &body), "s\nReset it here: soon");
        // languages without spaces have long words
        let chinese = "会议".repeat(50);
        assert_eq!(plain("s", &chinese), format!("s\n{chinese}"));
    }

    #[test]
    fn readable_text_keeps_its_lines() {
        let mail = |subject: &str, plain: &str, html: Option<&str>| MailText {
            subject: Some(subject.into()),
            plain: Some(plain.into()),
            html: html.map(Into::into),
            ..Default::default()
        };
        let body = "Hi,\r\n\r\n\r\nsee https://example.com/a\u{200b}\r\n-- \r\nJane";
        let expected = "Hi,\n\nsee https://example.com/a\n--\nJane";
        assert_eq!(
            readable(&mail("plan", body, None)),
            (expected.into(), false)
        );

        let reply = "Yes\n\nOn Mon, 5 Jan 2026 at 10:00, Bob <bob@example.com> wrote:\n> old";
        assert_eq!(
            readable(&mail("Re: plan", reply, None)),
            ("Yes".into(), true)
        );
        let forward = "fyi\n> old";
        assert_eq!(
            readable(&mail("Fwd: plan", forward, None)),
            (forward.into(), false)
        );

        let html = "<p>The meeting moves to Thursday</p><script>x()</script>";
        assert_eq!(
            readable(&mail("s", "", Some(html))).0,
            "The meeting moves to Thursday"
        );
        let html =
            "<style>p{}</style><div title=\"a > b\">1 < 2 &amp;\n <b>f&uuml;r</b> dich<br>x</div>\
                    <!-- <p>no</p> --><p>Bye</p><pre>a\n  b</pre><svg><title/></svg>\
                    <dl><dt>Total</dt><dd>12</dd></dl><blockquote>Best <p>shop</p></blockquote>";
        let shown = "1 < 2 & für dich\nx\n\nBye\n\na\nb\n\nTotal\n12\n\nBest\n\nshop";
        assert_eq!(readable(&mail("s", "", Some(html))), (shown.into(), false));
        let html = "Yes<div class=yahoo_quoted><div>On Monday</div></div>";
        assert_eq!(
            readable(&mail("Re: s", "", Some(html))),
            ("Yes".into(), true)
        );
        assert_eq!(readable(&mail("Fw: s", "", Some(html))).0, "Yes\nOn Monday");
    }

    #[test]
    fn an_answer_can_be_anywhere_around_the_quotes() {
        let read = |plain: &str, html: Option<&str>| {
            let subject = "Re: Thursday".to_owned();
            readable(&MailText {
                subject: Some(subject),
                plain: Some(plain.into()),
                html: html.map(Into::into),
                ..Default::default()
            })
        };
        let wrote = "On Mon, 5 Jan 2026 at 10:00, Bob\n<bob@example.com> wrote:";
        let below = format!("{wrote}\n> Can you come?\n\nYes, at nine.");
        assert_eq!(read(&below, None), ("Yes, at nine.".into(), true));
        let between = format!("Hi,\n{wrote}\n> When?\nAt nine.\n> Who?\nEve.");
        assert_eq!(read(&between, None), ("Hi,\nAt nine.\nEve.".into(), true));
        // it is not clear what is old here
        let unmarked = format!("Yes\n{wrote}\nCan you come?");
        assert_eq!(read(&unmarked, None), ("Yes".into(), true));

        let html = "<div>Am 05.01.26 um 10:00 schrieb Bob:<br></div><blockquote>When?</blockquote>\
                    <p>At nine.</p>";
        assert_eq!(read("", Some(html)), ("At nine.".into(), true));
        let unclosed = "<div>Yes.<blockquote><div>Can you?</div>Bob</div><div>Bring it.</div>";
        assert_eq!(read("", Some(unclosed)), ("Yes.\nBring it.".into(), true));

        let booking = "Von: Berlin\nNach: Bonn\nDatum: 05.01.2026\nGleis 18";
        let booking = MailText {
            subject: Some("Ihre Buchung".into()),
            plain: Some(booking.into()),
            ..Default::default()
        };
        assert!(readable(&booking).0.ends_with("Gleis 18"));
    }

    #[test]
    fn hostile_html_takes_no_time() {
        let many = |it: &str| it.repeat(50_000);
        let start = std::time::Instant::now();
        for html in [
            many("<div>"),
            format!("<p {}>end", many("a=1 ")),
            format!("<p>{}{}", many("<b a=i>"), many("<p>x")),
            many("<p a=\"<"),
            many("<!--"),
            many("<style>"),
            many("&amp;< "),
            many("<"),
        ] {
            lines_of(&html, true);
        }
        // takes under a second, quadratic time would be minutes
        assert!(start.elapsed().as_secs() < 10);
    }

    #[test]
    fn long_mails_are_cut_between_characters() {
        let text = plain("s", &"ü ".repeat(5000));
        assert_eq!(text.chars().count(), MAX_CHARS);
    }
}
