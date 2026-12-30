//! Split CSS outside quotes, comments and nested blocks.

use std::ops::Range;

/// `head;` or `head { body }`.
pub struct Statement<'a> {
   pub head: &'a str,
   pub body: Option<&'a str>,
}

/// Past what starts at byte `at`: a string, an unquoted `url(…)`, whose
/// address is anything up to its `)`, a `\` and the byte it escapes, or that
/// byte alone. One that does not
/// close on its line is neither, so a mistake spoils no more than it must.
/// `unclosed` keeps how far each close was looked for in vain, since no later
/// start before there finds one either.
fn past(bytes: &[u8], at: usize, unclosed: &mut [usize; 3]) -> usize {
   let (close, unclosed) = match bytes[at] {
      b'"' => (b'"', &mut unclosed[0]),
      b'\'' => (b'\'', &mut unclosed[1]),
      b'u' | b'U' if unquoted_url(bytes, at) => (b')', &mut unclosed[2]),
      b'\\' => return (at + 2).min(bytes.len()),
      _ => return at + 1,
   };
   if at < *unclosed {
      return at + 1;
   }
   let mut end = at + 1;
   while let Some(&byte) = bytes.get(end) {
      end += match byte {
         b'\\' => 2,
         b'\n' => break,
         _ if byte == close => return end + 1,
         _ => 1,
      };
   }
   *unclosed = end;
   at + 1
}

fn unquoted_url(bytes: &[u8], at: usize) -> bool {
   let in_name = bytes[..at].last().is_some_and(|byte| {
      byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') || !byte.is_ascii()
   });
   !in_name
      && starts(&bytes[at..], b"url(")
      && !matches!(bytes[at + 4..].trim_ascii_start(), [b'"' | b'\'', ..])
}

fn starts(text: &[u8], word: &[u8]) -> bool {
   text
      .get(..word.len())
      .is_some_and(|start| start.eq_ignore_ascii_case(word))
}

/// Where each comment of `css` is, also one that is never closed. The code of
/// a `@shader` block has `//` comments too, which may hold a lone brace.
pub fn comments(css: &str) -> impl Iterator<Item = Range<usize>> + '_ {
   let bytes = css.as_bytes();
   let mut at = 0;
   let mut shader = None;
   let mut unclosed = [0; 3];
   std::iter::from_fn(move || {
      while let Some(&byte) = bytes.get(at) {
         let start = at;
         let rest = &bytes[at..];
         let close = match (byte, shader) {
            (b'/', _) if rest.starts_with(b"/*") => Some("*/"),
            (b'/', Some(1..)) if rest.starts_with(b"//") => Some("\n"),
            _ => None,
         };
         if let Some(close) = close {
            let inside = start + 2;
            at = css[inside..]
               .find(close)
               .map_or(css.len(), |len| inside + len + close.len());
            return Some(start..at);
         }
         shader = match (byte, shader) {
            (b'@', None) if starts(rest, b"@shader") => Some(0_usize),
            (b'{', Some(open)) => Some(open + 1),
            (b'}', Some(open)) => open.checked_sub(1).filter(|&open| open > 0),
            _ => shader,
         };
         at = past(bytes, at, &mut unclosed);
      }
      None
   })
}

/// Each byte of `text` outside strings and parentheses, a `)` that closes
/// none, and each brace outside strings: a `(` that is never closed ends with
/// its block.
pub fn bare(text: &str) -> impl Iterator<Item = (usize, u8)> + '_ {
   let bytes = text.as_bytes();
   let mut next = 0;
   let mut depth = 0usize;
   let mut unclosed = [0; 3];
   std::iter::from_fn(move || {
      while let Some(&byte) = bytes.get(next) {
         let at = next;
         next = past(bytes, at, &mut unclosed);
         match byte {
            b'"' | b'\'' => {},
            b'(' => depth += 1,
            b')' if depth > 0 => depth -= 1,
            b'{' | b'}' => {
               depth = 0;
               return Some((at, byte));
            },
            _ if depth == 0 => return Some((at, byte)),
            _ => {},
         }
      }
      None
   })
}

/// `text` before and after its first `byte` outside strings and parentheses:
/// after a `(`, its `)`.
pub fn split_once(text: &str, byte: u8) -> Option<(&str, &str)> {
   let (at, _) = bare(text).find(|&(_, found)| found == byte)?;
   Some((&text[..at], &text[at + 1..]))
}

pub fn statements(text: &str) -> Vec<Statement<'_>> {
   let mut found = Vec::new();
   let mut start = 0;
   let mut depth = 0usize;
   let mut open = 0;
   for (at, byte) in bare(text) {
      match byte {
         b';' if depth == 0 => {
            push(&mut found, text, start, at, None);
            start = at + 1;
         },
         b'{' => {
            if depth == 0 {
               open = at;
            }
            depth += 1;
         },
         b'}' if depth > 0 => {
            depth -= 1;
            if depth == 0 {
               let body = &text[open + 1..at];
               push(&mut found, text, start, open, Some(body));
               start = at + 1;
            }
         },
         _ => {},
      }
   }
   if depth > 0 {
      let body = &text[open + 1..];
      push(&mut found, text, start, open, Some(body));
      return found;
   }
   if !text[start..].trim().is_empty() {
      push(&mut found, text, start, text.len(), None);
   }
   found
}

fn push<'a>(
   found: &mut Vec<Statement<'a>>,
   text: &'a str,
   start: usize,
   end: usize,
   body: Option<&'a str>,
) {
   let raw = &text[start..end];
   let head = raw.trim();
   if head.is_empty() && body.is_none() {
      return;
   }
   found.push(Statement { head, body });
}

pub fn declarations(body: &str) -> impl Iterator<Item = (&str, &str)> {
   statements(body).into_iter().filter_map(|statement| {
      if statement.body.is_some() {
         return None;
      }
      let (key, value) = statement.head.split_once(':')?;
      let (key, value) = (key.trim(), value.trim());
      (!key.is_empty() && !value.is_empty()).then_some((key, value))
   })
}
