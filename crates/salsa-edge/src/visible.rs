//! An agent's words as a person who decides on them reads them: nothing in them hides.
//!
//! A person confirms the words they see, so what a screen draws as nothing is written out:
//! - a control character other than a line break or a tab, a character that turns the text's
//!   direction, one of no width, and a blank that isn't a space: `[U+202e]`;
//! - spaces and tabs at a line's end, and twenty spaces or more: `[60 blank]`;
//! - four line breaks or more together: `[40 line breaks]`.
//!
//! The web client's `shown` (`web/packages/client/src/shown.ts`) says the same: the cases of both
//! tests are the same.

/// Whether `c` shows as nothing, or changes how what is beside it shows.
fn hides(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c,
            '\u{a0}' | '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{115f}' | '\u{1160}' | '\u{1680}' | '\u{180e}'
            | '\u{2000}'..='\u{200f}' | '\u{2028}'..='\u{202f}' | '\u{205f}'..='\u{206f}'
            | '\u{2800}' | '\u{3000}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// Writes `run`, the blanks before a line's next character or (`last`) at its end.
fn blanks(out: &mut String, run: &mut String, last: bool) {
    let n = run.chars().count();
    if n > 0 && (last || (n >= 20 && !run.contains('\t'))) {
        out.push_str(&format!("[{n} blank]"));
    } else {
        out.push_str(run);
    }
    run.clear();
}

/// `text` with what hides in it written out.
pub(crate) fn visible(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => run.push(c),
            '\n' => {
                blanks(&mut out, &mut run, true);
                let mut breaks = 1;
                while chars.next_if_eq(&'\n').is_some() {
                    breaks += 1;
                }
                if breaks >= 4 {
                    out.push_str(&format!("\n[{breaks} line breaks]\n"));
                } else {
                    out.extend(std::iter::repeat_n('\n', breaks));
                }
            }
            _ => {
                blanks(&mut out, &mut run, false);
                if hides(c) {
                    out.push_str(&format!("[U+{:x}]", c as u32));
                } else {
                    out.push(c);
                }
            }
        }
    }
    blanks(&mut out, &mut run, true);
    out
}

#[cfg(test)]
mod tests {
    use super::visible;

    /// The same cases as `web/packages/elements/src/shown.test.ts`.
    #[test]
    fn what_hides_is_written_out() {
        for (text, shown) in [
            ("ls -l\n\tcat a", "ls -l\n\tcat a"),
            ("a\r\nb\rc", "a\nb[U+d]c"),
            ("pay 10\u{202e}001 now", "pay 10[U+202e]001 now"),
            (
                "rm\u{200b} -rf\u{a0}/x\u{1b}[2K",
                "rm[U+200b] -rf[U+a0]/x[U+1b][2K",
            ),
            ("tag\u{e0041}", "tag[U+e0041]"),
            ("end  \nof\t", "end[2 blank]\nof[1 blank]"),
            ("a\n\nb\n\n\nc", "a\n\nb\n\n\nc"),
            (
                "yes\n\n\n\n\nbut not this",
                "yes\n[5 line breaks]\nbut not this",
            ),
            ("a                         b", "a[25 blank]b"),
            ("Grüße, 東京 👍 é", "Grüße, 東京 👍 é"),
            ("", ""),
        ] {
            assert_eq!(visible(text), shown, "{text:?}");
        }
    }
}
