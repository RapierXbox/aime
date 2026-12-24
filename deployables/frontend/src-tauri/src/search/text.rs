//! What leaves the device of a mail: sender, subject and the start of its own text, without html,
//! links, signature and quoted history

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

pub fn first_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn is_forward(subject: &str) -> bool {
    let subject = subject.trim_start().to_lowercase();
    ["fwd:", "fw:", "wg:"]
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
    // "On 1 Jan 2026, Name <a@b> wrote:", wrapped to a few lines when it is long
    if line.starts_with("on ") || line.starts_with("am ") {
        let start = lines[..lines.len().min(3)].join(" ").to_lowercase();
        return [" wrote:", " schrieb"].iter().any(|verb| {
            start.find(verb).is_some_and(|at| {
                start[at..].contains(':') && start[..at].contains(|c: char| c.is_ascii_digit())
            })
        });
    }
    false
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
fn is_invisible(c: char) -> bool {
    (c.is_control() && !c.is_whitespace())
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\u{fffc}')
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
    fn long_mails_are_cut_between_characters() {
        let text = plain("s", &"ü ".repeat(5000));
        assert_eq!(text.chars().count(), MAX_CHARS);
    }
}
