//! Custom syntax highlighting for chat codeblocks (`ShikiCodeblocks`).
//!
//! Hooks `highlight_codeblock(lang, code, ..)` and, when a plugin registers a
//! theme, tokenizes supported languages into 24-bit truecolor ANSI escapes
//! (`\x1b[38;2;R;G;Bm`) and delegates to Discord's own `"ansi"` path. That
//! keeps every `HighlightedCode` and `HighlightSpan` natively allocated and
//! layout-independent while leaving plain copyable text untouched.

use std::{
   fmt::Write as _,
   sync::{
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;

/// `highlight_codeblock(sret, lang.ptr, lang.len, code.ptr, code.len, flag)`.
type HighlightFn = unsafe extern "C" fn(
   *mut u8,
   *const u8,
   usize,
   *const u8,
   usize,
   usize,
) -> *mut u8;

/// Default upper bound on code length handled by custom highlighting.
pub const DEFAULT_MAX_BYTES: usize = 32_768;
/// Hard ceiling so huge pastes never stall a UI frame.
const HARD_MAX_BYTES: usize = 131_072;

/// An RGB triplet (`#RRGGBB`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
   /// Parses `#RRGGBB` or `RRGGBB`.
   #[must_use]
   pub fn parse_hex(raw: &str) -> Option<Self> {
      let trimmed = raw.trim();
      let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
      if hex.len() != 6 || !hex.is_ascii() {
         return None;
      }
      let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
      let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
      let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
      Some(Self(r, g, b))
   }
}

/// Token colors matching standard Shiki / `TextMate` scopes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
   pub plain:       Rgb,
   pub comment:     Rgb,
   pub keyword:     Rgb,
   pub string:      Rgb,
   pub number:      Rgb,
   pub function:    Rgb,
   pub ty:          Rgb,
   pub attribute:   Rgb,
   pub operator:    Rgb,
   pub punctuation: Rgb,
   pub constant:    Rgb,
   pub diff_add:    Rgb,
   pub diff_del:    Rgb,
   pub diff_hunk:   Rgb,
}

impl Palette {
   /// Returns a built-in Shiki theme palette by name.
   #[must_use]
   pub fn preset(name: &str) -> Option<Self> {
      match name.trim().to_ascii_lowercase().as_str() {
         "one-dark-pro" | "onedark" | "one-dark" => Some(ONE_DARK_PRO),
         "catppuccin-mocha" | "catppuccin" | "mocha" => Some(CATPPUCCIN_MOCHA),
         "tokyo-night" | "tokyonight" => Some(TOKYO_NIGHT),
         "github-dark" | "github" => Some(GITHUB_DARK),
         "dracula" => Some(DRACULA),
         "nord" => Some(NORD),
         "gruvbox-dark" | "gruvbox" => Some(GRUVBOX_DARK),
         "rose-pine" | "rosepine" => Some(ROSE_PINE),
         "vesper" => Some(VESPER),
         "ayu-dark" | "ayu" => Some(AYU_DARK),
         _ => None,
      }
   }

   /// Overrides a single scope color by name.
   pub fn set_scope(&mut self, scope: &str, color: Rgb) {
      match scope.trim().to_ascii_lowercase().as_str() {
         "plain" | "foreground" | "text" => self.plain = color,
         "comment" | "comments" => self.comment = color,
         "keyword" | "keywords" => self.keyword = color,
         "string" | "strings" => self.string = color,
         "number" | "numbers" | "literal" => self.number = color,
         "function" | "functions" | "method" => self.function = color,
         "type" | "types" | "class" => self.ty = color,
         "attribute" | "decorator" | "tag" | "property" => self.attribute = color,
         "operator" | "operators" => self.operator = color,
         "punctuation" => self.punctuation = color,
         "constant" | "constants" => self.constant = color,
         "diff_add" | "diffadd" | "inserted" => self.diff_add = color,
         "diff_del" | "diffdel" | "deleted" => self.diff_del = color,
         "diff_hunk" | "diffhunk" => self.diff_hunk = color,
         _ => {},
      }
   }
}

pub const ONE_DARK_PRO: Palette = Palette {
   plain:       Rgb(0xAB, 0xB2, 0xBF),
   comment:     Rgb(0x7F, 0x84, 0x8E),
   keyword:     Rgb(0xC6, 0x78, 0xDD),
   string:      Rgb(0x98, 0xC3, 0x79),
   number:      Rgb(0xD1, 0x9A, 0x66),
   function:    Rgb(0x61, 0xAF, 0xEF),
   ty:          Rgb(0xE5, 0xC0, 0x7B),
   attribute:   Rgb(0xE0, 0x6C, 0x75),
   operator:    Rgb(0x56, 0xB6, 0xC2),
   punctuation: Rgb(0xAB, 0xB2, 0xBF),
   constant:    Rgb(0xD1, 0x9A, 0x66),
   diff_add:    Rgb(0x98, 0xC3, 0x79),
   diff_del:    Rgb(0xE0, 0x6C, 0x75),
   diff_hunk:   Rgb(0x61, 0xAF, 0xEF),
};

const CATPPUCCIN_MOCHA: Palette = Palette {
   plain:       Rgb(0xCD, 0xD6, 0xF4),
   comment:     Rgb(0x6C, 0x70, 0x86),
   keyword:     Rgb(0xCB, 0xA6, 0xF7),
   string:      Rgb(0xA6, 0xE3, 0xA1),
   number:      Rgb(0xFA, 0xB3, 0x87),
   function:    Rgb(0x89, 0xB4, 0xFA),
   ty:          Rgb(0xF9, 0xE2, 0xAF),
   attribute:   Rgb(0xF3, 0x8B, 0xA8),
   operator:    Rgb(0x89, 0xDC, 0xEB),
   punctuation: Rgb(0x93, 0x99, 0xB2),
   constant:    Rgb(0xFA, 0xB3, 0x87),
   diff_add:    Rgb(0xA6, 0xE3, 0xA1),
   diff_del:    Rgb(0xF3, 0x8B, 0xA8),
   diff_hunk:   Rgb(0x89, 0xB4, 0xFA),
};

const TOKYO_NIGHT: Palette = Palette {
   plain:       Rgb(0xC0, 0xCA, 0xF5),
   comment:     Rgb(0x56, 0x5F, 0x89),
   keyword:     Rgb(0xBB, 0x9A, 0xF7),
   string:      Rgb(0x9E, 0xCE, 0x6A),
   number:      Rgb(0xFF, 0x9E, 0x64),
   function:    Rgb(0x7A, 0xA2, 0xF7),
   ty:          Rgb(0x2A, 0xC3, 0xDE),
   attribute:   Rgb(0xF7, 0x76, 0x8E),
   operator:    Rgb(0x89, 0xDD, 0xFF),
   punctuation: Rgb(0x9A, 0xA5, 0xCE),
   constant:    Rgb(0xFF, 0x9E, 0x64),
   diff_add:    Rgb(0x9E, 0xCE, 0x6A),
   diff_del:    Rgb(0xF7, 0x76, 0x8E),
   diff_hunk:   Rgb(0x7D, 0xCF, 0xFF),
};

const GITHUB_DARK: Palette = Palette {
   plain:       Rgb(0xE6, 0xED, 0xF3),
   comment:     Rgb(0x8B, 0x94, 0x9E),
   keyword:     Rgb(0xFF, 0x7B, 0x72),
   string:      Rgb(0xA5, 0xD6, 0xFF),
   number:      Rgb(0x79, 0xC0, 0xFF),
   function:    Rgb(0xD2, 0xA8, 0xFF),
   ty:          Rgb(0xFF, 0xA6, 0x57),
   attribute:   Rgb(0x7E, 0xE7, 0x87),
   operator:    Rgb(0xFF, 0x7B, 0x72),
   punctuation: Rgb(0xC9, 0xD1, 0xD9),
   constant:    Rgb(0x79, 0xC0, 0xFF),
   diff_add:    Rgb(0x7E, 0xE7, 0x87),
   diff_del:    Rgb(0xFF, 0xA1, 0x98),
   diff_hunk:   Rgb(0x79, 0xC0, 0xFF),
};

const DRACULA: Palette = Palette {
   plain:       Rgb(0xF8, 0xF8, 0xF2),
   comment:     Rgb(0x62, 0x72, 0xA4),
   keyword:     Rgb(0xFF, 0x79, 0xC6),
   string:      Rgb(0xF1, 0xFA, 0x8C),
   number:      Rgb(0xBD, 0x93, 0xF9),
   function:    Rgb(0x50, 0xFA, 0x7B),
   ty:          Rgb(0x8B, 0xE9, 0xFD),
   attribute:   Rgb(0x50, 0xFA, 0x7B),
   operator:    Rgb(0xFF, 0x79, 0xC6),
   punctuation: Rgb(0xF8, 0xF8, 0xF2),
   constant:    Rgb(0xBD, 0x93, 0xF9),
   diff_add:    Rgb(0x50, 0xFA, 0x7B),
   diff_del:    Rgb(0xFF, 0x55, 0x55),
   diff_hunk:   Rgb(0x8B, 0xE9, 0xFD),
};

const NORD: Palette = Palette {
   plain:       Rgb(0xD8, 0xDE, 0xE9),
   comment:     Rgb(0x61, 0x6E, 0x88),
   keyword:     Rgb(0x81, 0xA1, 0xC1),
   string:      Rgb(0xA3, 0xBE, 0x8C),
   number:      Rgb(0xB4, 0x8E, 0xAD),
   function:    Rgb(0x88, 0xC0, 0xD0),
   ty:          Rgb(0x8F, 0xBC, 0xBB),
   attribute:   Rgb(0xD0, 0x87, 0x70),
   operator:    Rgb(0x81, 0xA1, 0xC1),
   punctuation: Rgb(0xEC, 0xEF, 0xF4),
   constant:    Rgb(0xEB, 0xCB, 0x8B),
   diff_add:    Rgb(0xA3, 0xBE, 0x8C),
   diff_del:    Rgb(0xBF, 0x61, 0x6A),
   diff_hunk:   Rgb(0x88, 0xC0, 0xD0),
};

const GRUVBOX_DARK: Palette = Palette {
   plain:       Rgb(0xEB, 0xDB, 0xB2),
   comment:     Rgb(0x92, 0x83, 0x74),
   keyword:     Rgb(0xFB, 0x49, 0x34),
   string:      Rgb(0xB8, 0xBB, 0x26),
   number:      Rgb(0xD3, 0x86, 0x9B),
   function:    Rgb(0x8E, 0xC0, 0x7C),
   ty:          Rgb(0xFA, 0xBD, 0x2F),
   attribute:   Rgb(0xFE, 0x80, 0x19),
   operator:    Rgb(0xFE, 0x80, 0x19),
   punctuation: Rgb(0xA8, 0x99, 0x84),
   constant:    Rgb(0xD3, 0x86, 0x9B),
   diff_add:    Rgb(0xB8, 0xBB, 0x26),
   diff_del:    Rgb(0xFB, 0x49, 0x34),
   diff_hunk:   Rgb(0x83, 0xA5, 0x98),
};

const ROSE_PINE: Palette = Palette {
   plain:       Rgb(0xE0, 0xDE, 0xF4),
   comment:     Rgb(0x6E, 0x6A, 0x86),
   keyword:     Rgb(0x31, 0x74, 0x8F),
   string:      Rgb(0xF6, 0xC1, 0x77),
   number:      Rgb(0xEB, 0xBC, 0xBA),
   function:    Rgb(0xEB, 0xBC, 0xBA),
   ty:          Rgb(0x9C, 0xCF, 0xD8),
   attribute:   Rgb(0xC4, 0xA7, 0xE7),
   operator:    Rgb(0x90, 0x8C, 0xAA),
   punctuation: Rgb(0x90, 0x8C, 0xAA),
   constant:    Rgb(0xEB, 0x6F, 0x92),
   diff_add:    Rgb(0x9C, 0xCF, 0xD8),
   diff_del:    Rgb(0xEB, 0x6F, 0x92),
   diff_hunk:   Rgb(0xC4, 0xA7, 0xE7),
};

const VESPER: Palette = Palette {
   plain:       Rgb(0xFF, 0xFF, 0xFF),
   comment:     Rgb(0x8B, 0x8B, 0x8B),
   keyword:     Rgb(0xA0, 0xA0, 0xA0),
   string:      Rgb(0x99, 0xFF, 0xE4),
   number:      Rgb(0xFF, 0xC7, 0x99),
   function:    Rgb(0xFF, 0xC7, 0x99),
   ty:          Rgb(0xFF, 0xC7, 0x99),
   attribute:   Rgb(0x99, 0xFF, 0xE4),
   operator:    Rgb(0xA0, 0xA0, 0xA0),
   punctuation: Rgb(0xA0, 0xA0, 0xA0),
   constant:    Rgb(0xFF, 0xC7, 0x99),
   diff_add:    Rgb(0x99, 0xFF, 0xE4),
   diff_del:    Rgb(0xFF, 0x80, 0x80),
   diff_hunk:   Rgb(0xFF, 0xC7, 0x99),
};

const AYU_DARK: Palette = Palette {
   plain:       Rgb(0xBF, 0xBD, 0xB6),
   comment:     Rgb(0x63, 0x6A, 0x72),
   keyword:     Rgb(0xFF, 0x8F, 0x40),
   string:      Rgb(0xAA, 0xD9, 0x4C),
   number:      Rgb(0xD2, 0xA6, 0xFF),
   function:    Rgb(0xFF, 0xB4, 0x54),
   ty:          Rgb(0x59, 0xC2, 0xFF),
   attribute:   Rgb(0xE6, 0xB6, 0x73),
   operator:    Rgb(0xF2, 0x96, 0x68),
   punctuation: Rgb(0xBF, 0xBD, 0xB6),
   constant:    Rgb(0xD2, 0xA6, 0xFF),
   diff_add:    Rgb(0xAA, 0xD9, 0x4C),
   diff_del:    Rgb(0xF0, 0x71, 0x78),
   diff_hunk:   Rgb(0x59, 0xC2, 0xFF),
};

/// Active highlighting configuration registered by a plugin.
#[derive(Clone, Debug)]
pub struct ThemeConfig {
   pub palette:         Palette,
   pub italic_comments: bool,
   pub bold_keywords:   bool,
   pub max_bytes:       usize,
}

impl Default for ThemeConfig {
   fn default() -> Self {
      Self {
         palette:         ONE_DARK_PRO,
         italic_comments: true,
         bold_keywords:   false,
         max_bytes:       DEFAULT_MAX_BYTES,
      }
   }
}

struct Holder {
   id:     u64,
   plugin: String,
   config: ThemeConfig,
}

static ORIG: OnceLock<HighlightFn> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static HOLDERS: RwLock<Vec<Holder>> = RwLock::new(Vec::new());

/// Installs the `highlight_codeblock` detour on desktop builds.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   #[cfg(not(any(x86_desktop, arm64_desktop)))]
   {
      let _ = (image, ix);
      return;
   }
   #[cfg(any(x86_desktop, arm64_desktop))]
   {
      let target = match crate::located::CODE_HIGHLIGHT.get(ix) {
         Ok(target) => target,
         Err(err) => {
            log::warn!("code highlight: {err}");
            return;
         },
      };
      // SAFETY: the locator verifies `target` is `highlight_codeblock` with at
      // most six register/stack arguments and an `Option<HighlightedCode>` sret.
      let Some(orig) = (unsafe {
         crate::hook_sret::<HighlightFn>(
            image,
            target,
            highlight_detour as *const () as usize,
            "code highlight: hook failed",
         )
      }) else {
         return;
      };
      let _ = ORIG.set(orig);
      log::info!("code highlight: hooked {target:#x}");
   }
}

/// Registers a theme holder; the most recently added holder takes precedence.
pub fn hold(id: u64, plugin: String, mut config: ThemeConfig) -> bool {
   if ORIG.get().is_none() {
      return false;
   }
   config.max_bytes = config.max_bytes.clamp(512, HARD_MAX_BYTES);
   let mut holders = HOLDERS.write().unwrap_or_else(PoisonError::into_inner);
   holders.push(Holder { id, plugin, config });
   ACTIVE.store(true, Ordering::Release);
   drop(holders);
   true
}

/// Releases a single theme holder by `id`.
pub fn release(id: u64) {
   let mut holders = HOLDERS.write().unwrap_or_else(PoisonError::into_inner);
   holders.retain(|entry| entry.id != id);
   ACTIVE.store(!holders.is_empty(), Ordering::Release);
   drop(holders);
}

/// Releases every theme holder owned by `plugin`.
pub fn unload(plugin: &str) {
   let mut holders = HOLDERS.write().unwrap_or_else(PoisonError::into_inner);
   holders.retain(|entry| entry.plugin != plugin);
   ACTIVE.store(!holders.is_empty(), Ordering::Release);
   drop(holders);
}

fn current_config() -> Option<ThemeConfig> {
   let holders = HOLDERS.read().unwrap_or_else(PoisonError::into_inner);
   let config = holders.last().map(|entry| entry.config.clone());
   drop(holders);
   config
}

unsafe extern "C" fn highlight_detour(
   sret: *mut u8,
   lang_ptr: *const u8,
   lang_len: usize,
   code_ptr: *const u8,
   code_len: usize,
   flag: usize,
) -> *mut u8 {
   let orig = *ORIG.wait();
   if ACTIVE.load(Ordering::Acquire)
      && !lang_ptr.is_null()
      && !code_ptr.is_null()
      && lang_len > 0
      && lang_len <= 64
      && code_len > 0
      && let Some(config) = current_config()
      && code_len <= config.max_bytes
   {
      // SAFETY: `lang_ptr..+lang_len` and `code_ptr..+code_len` are live Rust
      // `&str` slices passed by Discord's caller.
      let lang_bytes = unsafe { std::slice::from_raw_parts(lang_ptr, lang_len) };
      let code_bytes = unsafe { std::slice::from_raw_parts(code_ptr, code_len) };
      if let (Ok(lang), Ok(code)) = (std::str::from_utf8(lang_bytes), std::str::from_utf8(code_bytes))
         && !lang.eq_ignore_ascii_case("ansi")
         && !code.as_bytes().contains(&0x1B)
         && let Ok(Some(ansi)) = std::panic::catch_unwind(|| render_ansi(lang, code, &config))
      {
         const ANSI_LANG: &[u8] = b"ansi";
         // SAFETY: forwards to Discord's own `"ansi"` highlighter path with a
         // live UTF-8 buffer; Discord copies plain text and allocates native spans.
         return unsafe {
            orig(
               sret,
               ANSI_LANG.as_ptr(),
               ANSI_LANG.len(),
               ansi.as_ptr(),
               ansi.len(),
               flag,
            )
         };
      }
   }
   // SAFETY: forwards caller arguments unchanged to Discord's original highlighter.
   unsafe { orig(sret, lang_ptr, lang_len, code_ptr, code_len, flag) }
}

/// Language family driving lexical rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lang {
   JsTs,
   Rust,
   Python,
   Go,
   CLike,
   Shell,
   Sql,
   Json,
   YamlToml,
   Markup,
   Css,
   Diff,
   Lua,
   Markdown,
}

fn classify_lang(raw: &str) -> Option<Lang> {
   match raw.trim().to_ascii_lowercase().as_str() {
      "js" | "javascript" | "mjs" | "cjs" | "jsx" | "ts" | "typescript" | "mts" | "cts" | "tsx" => {
         Some(Lang::JsTs)
      },
      "rs" | "rust" => Some(Lang::Rust),
      "py" | "python" | "py3" | "rb" | "ruby" | "ex" | "elixir" | "nix" => Some(Lang::Python),
      "go" | "golang" => Some(Lang::Go),
      "c" | "h" | "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" | "cs" | "csharp" | "java"
      | "kt" | "kotlin" | "swift" | "php" | "zig" | "dart" | "proto" | "protobuf" | "graphql"
      | "gql" => Some(Lang::CLike),
      "sh" | "bash" | "zsh" | "shell" | "fish" | "ps1" | "powershell" | "dockerfile" | "docker"
      | "makefile" | "make" => Some(Lang::Shell),
      "sql" | "postgres" | "postgresql" | "sqlite" | "mysql" => Some(Lang::Sql),
      "json" | "jsonc" | "json5" => Some(Lang::Json),
      "yaml" | "yml" | "toml" | "ini" | "conf" | "cfg" | "env" => Some(Lang::YamlToml),
      "html" | "htm" | "xml" | "svg" | "vue" | "svelte" => Some(Lang::Markup),
      "css" | "scss" | "sass" | "less" => Some(Lang::Css),
      "diff" | "patch" => Some(Lang::Diff),
      "lua" | "hs" | "haskell" => Some(Lang::Lua),
      "md" | "markdown" => Some(Lang::Markdown),
      _ => None,
   }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenKind {
   Plain,
   Comment,
   Keyword,
   String,
   Number,
   Function,
   Type,
   Attribute,
   Operator,
   Punctuation,
   Constant,
   DiffAdd,
   DiffDel,
   DiffHunk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Style {
   color:  Rgb,
   bold:   bool,
   italic: bool,
}

const fn style_for(kind: TokenKind, config: &ThemeConfig) -> Style {
   let p = &config.palette;
   match kind {
      TokenKind::Plain => Style { color: p.plain, bold: false, italic: false },
      TokenKind::Comment => Style {
         color:  p.comment,
         bold:   false,
         italic: config.italic_comments,
      },
      TokenKind::Keyword => Style {
         color:  p.keyword,
         bold:   config.bold_keywords,
         italic: false,
      },
      TokenKind::String => Style { color: p.string, bold: false, italic: false },
      TokenKind::Number => Style { color: p.number, bold: false, italic: false },
      TokenKind::Function => Style { color: p.function, bold: false, italic: false },
      TokenKind::Type => Style { color: p.ty, bold: false, italic: false },
      TokenKind::Attribute => Style { color: p.attribute, bold: false, italic: false },
      TokenKind::Operator => Style { color: p.operator, bold: false, italic: false },
      TokenKind::Punctuation => Style { color: p.punctuation, bold: false, italic: false },
      TokenKind::Constant => Style { color: p.constant, bold: false, italic: false },
      TokenKind::DiffAdd => Style { color: p.diff_add, bold: false, italic: false },
      TokenKind::DiffDel => Style { color: p.diff_del, bold: false, italic: false },
      TokenKind::DiffHunk => Style { color: p.diff_hunk, bold: false, italic: false },
   }
}

/// One syntax-highlighted run inside a code line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StyledSpan<'a> {
   pub text:   &'a str,
   pub color:  Rgb,
   pub bold:   bool,
   pub italic: bool,
}

/// Tokenizes `code` for `lang` into lines of styled spans using the active
/// `ShikiCodeblocks` theme (falling back to `ONE_DARK_PRO` when none is
/// registered). Returns `None` when `lang` is unsupported or `code` is empty
/// or exceeds the active byte limit.
#[must_use]
pub fn highlight_lines<'a>(lang: &str, code: &'a str) -> Option<Vec<Vec<StyledSpan<'a>>>> {
   let config = current_config().unwrap_or_default();
   if code.is_empty() || code.len() > config.max_bytes {
      return None;
   }
   let family = classify_lang(lang)?;
   let tokens = tokenize(family, code);
   if tokens.is_empty() {
      return None;
   }
   let mut lines: Vec<Vec<StyledSpan<'a>>> = vec![Vec::new()];
   for (range_start, range_end, kind) in tokens {
      let slice = &code[range_start..range_end];
      if slice.is_empty() {
         continue;
      }
      let style = style_for(kind, &config);
      let mut parts = slice.split('\n');
      if let Some(first) = parts.next()
         && !first.is_empty()
      {
         push_styled_span(lines.last_mut().expect("at least one line"), first, style);
      }
      for rest in parts {
         let mut next_line = Vec::new();
         if !rest.is_empty() {
            push_styled_span(&mut next_line, rest, style);
         }
         lines.push(next_line);
      }
   }
   Some(lines)
}

fn push_styled_span<'a>(line: &mut Vec<StyledSpan<'a>>, text: &'a str, style: Style) {
   line.push(StyledSpan {
      text,
      color:  style.color,
      bold:   style.bold,
      italic: style.italic,
   });
}

/// Tokenizes `code` for `lang` and emits a 24-bit ANSI truecolor string whose
/// stripped plain text is guaranteed to equal `code` byte-for-byte.
#[must_use]
pub fn render_ansi(lang: &str, code: &str, config: &ThemeConfig) -> Option<String> {
   let family = classify_lang(lang)?;
   let tokens = tokenize(family, code);
   if tokens.is_empty() {
      return None;
   }
   let mut out = String::with_capacity(code.len() + tokens.len() * 14);
   let mut active: Option<Style> = None;
   for (range_start, range_end, kind) in tokens {
      let text = &code[range_start..range_end];
      if text.is_empty() {
         continue;
      }
      // Keep pure whitespace under the current style to avoid extra spans.
      if text.bytes().all(|b| b == b' ' || b == b'\t' || b == b'\r' || b == b'\n') {
         out.push_str(text);
         continue;
      }
      let next = style_for(kind, config);
      if active != Some(next) {
         if active.is_some() {
            out.push_str("\x1b[0m");
         }
         out.push_str("\x1b[");
         if next.bold {
            out.push_str("1;");
         }
         if next.italic {
            out.push_str("3;");
         }
         let _ = write!(
            out,
            "38;2;{};{};{}m",
            next.color.0, next.color.1, next.color.2
         );
         active = Some(next);
      }
      out.push_str(text);
   }
   if active.is_some() {
      out.push_str("\x1b[0m");
   }
   Some(out)
}

fn tokenize(lang: Lang, code: &str) -> Vec<(usize, usize, TokenKind)> {
   match lang {
      Lang::Diff => tokenize_diff(code),
      Lang::Markdown => tokenize_markdown(code),
      Lang::Markup => tokenize_markup(code),
      _ => tokenize_code(lang, code),
   }
}

fn tokenize_diff(code: &str) -> Vec<(usize, usize, TokenKind)> {
   let mut out = Vec::new();
   let mut offset = 0;
   for line in code.split_inclusive('\n') {
      let kind = if line.starts_with("@@") {
         TokenKind::DiffHunk
      } else if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") {
         TokenKind::Keyword
      } else if line.starts_with('+') {
         TokenKind::DiffAdd
      } else if line.starts_with('-') {
         TokenKind::DiffDel
      } else {
         TokenKind::Plain
      };
      out.push((offset, offset + line.len(), kind));
      offset += line.len();
   }
   out
}

fn tokenize_markdown(code: &str) -> Vec<(usize, usize, TokenKind)> {
   let mut out = Vec::new();
   let mut offset = 0;
   for line in code.split_inclusive('\n') {
      let trimmed = line.trim_start();
      let kind = if trimmed.starts_with('#') {
         TokenKind::Keyword
      } else if trimmed.starts_with('>') {
         TokenKind::Comment
      } else if trimmed.starts_with("```") {
         TokenKind::Attribute
      } else if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
         TokenKind::Function
      } else {
         TokenKind::Plain
      };
      out.push((offset, offset + line.len(), kind));
      offset += line.len();
   }
   out
}

fn tokenize_markup(code: &str) -> Vec<(usize, usize, TokenKind)> {
   let bytes = code.as_bytes();
   let len = bytes.len();
   let mut out = Vec::new();
   let mut i = 0;
   while i < len {
      if bytes[i..].starts_with(b"<!--") {
         let end = find_bytes(bytes, i + 4, b"-->").map_or(len, |pos| pos + 3);
         out.push((i, end, TokenKind::Comment));
         i = end;
      } else if bytes[i] == b'<' {
         let start = i;
         i += 1;
         if i < len && (bytes[i] == b'/' || bytes[i] == b'!' || bytes[i] == b'?') {
            i += 1;
         }
         out.push((start, i, TokenKind::Punctuation));
         let name_start = i;
         while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':')) {
            i += 1;
         }
         if i > name_start {
            out.push((name_start, i, TokenKind::Attribute));
         }
         while i < len && bytes[i] != b'>' {
            if bytes[i] == b'"' || bytes[i] == b'\'' {
               let end = scan_quoted(bytes, i, bytes[i], true);
               out.push((i, end, TokenKind::String));
               i = end;
            } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
               let attr_start = i;
               while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':')) {
                  i += 1;
               }
               out.push((attr_start, i, TokenKind::Number));
            } else if bytes[i] == b'=' || bytes[i] == b'/' {
               out.push((i, i + 1, TokenKind::Operator));
               i += 1;
            } else {
               let ws_start = i;
               i = next_char_boundary(code, i);
               out.push((ws_start, i, TokenKind::Plain));
            }
         }
         if i < len && bytes[i] == b'>' {
            out.push((i, i + 1, TokenKind::Punctuation));
            i += 1;
         }
      } else {
         let start = i;
         while i < len && bytes[i] != b'<' {
            i += 1;
         }
         out.push((start, i, TokenKind::Plain));
      }
   }
   out
}

#[expect(
   clippy::too_many_lines,
   reason = "linear single-pass scanner keeping each token rule readable in one place"
)]
fn tokenize_code(lang: Lang, code: &str) -> Vec<(usize, usize, TokenKind)> {
   let bytes = code.as_bytes();
   let len = bytes.len();
   let mut out = Vec::with_capacity(len / 4 + 8);
   let mut i = 0;

   let hash_comments = matches!(lang, Lang::Python | Lang::Shell | Lang::YamlToml);
   let slash_comments = matches!(
      lang,
      Lang::JsTs | Lang::Rust | Lang::Go | Lang::CLike | Lang::Css | Lang::Json
   );
   let dash_comments = matches!(lang, Lang::Sql | Lang::Lua);

   while i < len {
      let b = bytes[i];
      if b.is_ascii_whitespace() {
         let start = i;
         while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
         }
         out.push((start, i, TokenKind::Plain));
         continue;
      }

      // Line and block comments.
      if slash_comments && i + 1 < len && b == b'/' && bytes[i + 1] == b'/' {
         let end = find_byte(bytes, i + 2, b'\n').unwrap_or(len);
         out.push((i, end, TokenKind::Comment));
         i = end;
         continue;
      }
      if slash_comments && i + 1 < len && b == b'/' && bytes[i + 1] == b'*' {
         let end = scan_block_comment(bytes, i, lang == Lang::Rust);
         out.push((i, end, TokenKind::Comment));
         i = end;
         continue;
      }
      if hash_comments && b == b'#' {
         let end = find_byte(bytes, i + 1, b'\n').unwrap_or(len);
         out.push((i, end, TokenKind::Comment));
         i = end;
         continue;
      }
      if dash_comments && i + 1 < len && b == b'-' && bytes[i + 1] == b'-' {
         let end = find_byte(bytes, i + 2, b'\n').unwrap_or(len);
         out.push((i, end, TokenKind::Comment));
         i = end;
         continue;
      }

      // Rust attributes (`#[...]` / `#![...]`) and C/C++ preprocessor (`#include`).
      if lang == Lang::Rust && b == b'#' && (bytes[i..].starts_with(b"#[") || bytes[i..].starts_with(b"#![")) {
         let end = scan_balanced(bytes, i, b'[', b']');
         out.push((i, end, TokenKind::Attribute));
         i = end;
         continue;
      }
      if lang == Lang::CLike && b == b'#' {
         let start = i;
         i += 1;
         while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
         }
         out.push((start, i, TokenKind::Attribute));
         continue;
      }

      // Decorators (`@decorator`) and CSS `@media` / `#hex` / `.class`.
      if b == b'@' && matches!(lang, Lang::JsTs | Lang::Python | Lang::CLike | Lang::Css) {
         let start = i;
         i += 1;
         while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-')) {
            i += 1;
         }
         out.push((start, i, TokenKind::Attribute));
         continue;
      }
      if lang == Lang::Css && b == b'#' && i + 1 < len && bytes[i + 1].is_ascii_hexdigit() {
         let start = i;
         i += 1;
         while i < len && bytes[i].is_ascii_hexdigit() {
            i += 1;
         }
         out.push((start, i, TokenKind::Number));
         continue;
      }

      // Rust raw strings `r#"..."#`.
      if lang == Lang::Rust
         && b == b'r'
         && let Some(end) = scan_rust_raw_string(bytes, i)
      {
         out.push((i, end, TokenKind::String));
         i = end;
         continue;
      }

      // Python triple-quoted strings.
      if lang == Lang::Python && (bytes[i..].starts_with(b"\"\"\"") || bytes[i..].starts_with(b"'''")) {
         let delim = &bytes[i..i + 3];
         let end = find_bytes(bytes, i + 3, delim).map_or(len, |pos| pos + 3);
         out.push((i, end, TokenKind::String));
         i = end;
         continue;
      }

      // Quoted strings (`"..."`, `'...'`, `` `...` ``).
      if b == b'"'
         || (b == b'`' && matches!(lang, Lang::JsTs | Lang::Go | Lang::Shell | Lang::Sql))
         || (b == b'\'' && !is_rust_lifetime(lang, bytes, i))
      {
         let allow_newline = b == b'`' || lang == Lang::Shell;
         let end = scan_quoted(bytes, i, b, allow_newline);
         // JSON object keys (`"key":`) get attribute/property color.
         let kind = if lang == Lang::Json && b == b'"' && next_non_ws_byte(bytes, end) == Some(b':') {
            TokenKind::Attribute
         } else {
            TokenKind::String
         };
         out.push((i, end, kind));
         i = end;
         continue;
      }

      // Rust lifetimes (`'a`, `'static`).
      if lang == Lang::Rust && b == b'\'' && i + 1 < len && is_ident_start(bytes[i + 1]) {
         let start = i;
         i += 1;
         while i < len && is_ident_continue(bytes[i]) {
            i += 1;
         }
         out.push((start, i, TokenKind::Attribute));
         continue;
      }

      // Numbers (decimal, hex, binary, octal, floats).
      if b.is_ascii_digit() || (b == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
         let end = scan_number(bytes, i);
         out.push((i, end, TokenKind::Number));
         i = end;
         continue;
      }

      // Shell variables (`$VAR`, `${VAR}`).
      if matches!(lang, Lang::Shell | Lang::CLike) && b == b'$' && i + 1 < len {
         let start = i;
         i += 1;
         if bytes[i] == b'{' {
            i = scan_balanced(bytes, start + 1, b'{', b'}');
         } else {
            while i < len && is_ident_continue(bytes[i]) {
               i += 1;
            }
         }
         out.push((start, i, TokenKind::Attribute));
         continue;
      }

      // Identifiers, keywords, types, functions, constants, YAML/TOML/CSS keys.
      if is_ident_start(b) {
         let start = i;
         i += 1;
         while i < len && (is_ident_continue(bytes[i]) || (matches!(lang, Lang::Css | Lang::YamlToml) && bytes[i] == b'-')) {
            i += 1;
         }
         // Rust macro invocation `foo!`.
         let is_rust_macro = lang == Lang::Rust && i < len && bytes[i] == b'!';
         if is_rust_macro {
            i += 1;
         }
         let word = &code[start..i];
         let kind = if is_rust_macro {
            TokenKind::Function
         } else if matches!(lang, Lang::YamlToml | Lang::Css)
            && matches!(next_non_ws_byte(bytes, i), Some(b':' | b'='))
         {
            TokenKind::Attribute
         } else {
            classify_ident(lang, word, next_non_ws_byte(bytes, i))
         };
         out.push((start, i, kind));
         continue;
      }

      // Multi-char operators.
      if matches!(
         b,
         b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'!' | b'<' | b'>' | b'&' | b'|' | b'^' | b'~' | b'?' | b':'
      ) {
         let start = i;
         i += 1;
         while i < len
            && i - start < 3
            && matches!(bytes[i], b'=' | b'>' | b'&' | b'|' | b':' | b'?' | b'.' | b'-' | b'+')
         {
            i += 1;
         }
         out.push((start, i, TokenKind::Operator));
         continue;
      }

      if matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b'.') {
         out.push((i, i + 1, TokenKind::Punctuation));
         i += 1;
         continue;
      }

      // Any other UTF-8 scalar (emojis, non-ASCII text, etc.).
      let next = next_char_boundary(code, i);
      out.push((i, next, TokenKind::Plain));
      i = next;
   }
   out
}

fn classify_ident(lang: Lang, word: &str, next_byte: Option<u8>) -> TokenKind {
   if is_literal_word(lang, word) {
      return TokenKind::Number;
   }
   if is_keyword(lang, word) {
      return TokenKind::Keyword;
   }
   if is_builtin_type(lang, word) {
      return TokenKind::Type;
   }
   if next_byte == Some(b'(') {
      return TokenKind::Function;
   }
   if is_screaming_const(word) {
      return TokenKind::Constant;
   }
   if word.as_bytes().first().is_some_and(u8::is_ascii_uppercase) && word.len() > 1 {
      return TokenKind::Type;
   }
   TokenKind::Plain
}

fn is_literal_word(lang: Lang, word: &str) -> bool {
   if lang == Lang::Sql {
      return matches!(
         word.to_ascii_uppercase().as_str(),
         "TRUE" | "FALSE" | "NULL"
      );
   }
   matches!(
      word,
      "true" | "false" | "True" | "False" | "null" | "nil" | "None" | "undefined" | "NaN" | "Infinity"
   )
}

fn is_keyword(lang: Lang, word: &str) -> bool {
   if lang == Lang::Sql {
      return matches!(
         word.to_ascii_uppercase().as_str(),
         "SELECT" | "FROM" | "WHERE" | "JOIN" | "LEFT" | "RIGHT" | "INNER" | "OUTER" | "ON"
            | "AND" | "OR" | "NOT" | "IN" | "IS" | "AS" | "ORDER" | "BY" | "GROUP" | "HAVING"
            | "LIMIT" | "OFFSET" | "INSERT" | "INTO" | "VALUES" | "UPDATE" | "SET" | "DELETE"
            | "CREATE" | "ALTER" | "DROP" | "TABLE" | "INDEX" | "VIEW" | "WITH" | "DISTINCT"
            | "CASE" | "WHEN" | "THEN" | "ELSE" | "END" | "UNION" | "ALL" | "RETURNING"
            | "PRIMARY" | "KEY" | "FOREIGN" | "REFERENCES" | "DEFAULT" | "UNIQUE" | "CONFLICT"
            | "DO" | "NOTHING" | "ASC" | "DESC" | "EXISTS" | "LIKE" | "ILIKE" | "BETWEEN"
      );
   }
   matches!(
      word,
      "if" | "else" | "elif" | "return" | "async" | "await" | "fn" | "pub" | "match" | "struct"
         | "enum" | "impl" | "trait" | "const" | "let" | "var" | "function" | "class" | "import"
         | "export" | "from" | "as" | "try" | "catch" | "except" | "throw" | "raise" | "finally"
         | "new" | "delete" | "typeof" | "instanceof" | "yield" | "def" | "lambda" | "with"
         | "pass" | "del" | "global" | "nonlocal" | "defer" | "go" | "select" | "chan"
         | "package" | "func" | "type" | "interface" | "namespace" | "module" | "using"
         | "template"
         | "virtual" | "override" | "where" | "unsafe" | "mut" | "ref" | "move" | "loop"
         | "while" | "for" | "in" | "of" | "break" | "continue" | "switch" | "case" | "default"
         | "do" | "mod" | "use" | "crate" | "extern" | "static" | "dyn" | "extends"
         | "implements" | "readonly" | "private" | "protected" | "public" | "abstract" | "final"
         | "synchronized" | "volatile" | "throws" | "local" | "then" | "end" | "elseif"
         | "repeat" | "until" | "and" | "or" | "not" | "is" | "fi" | "done" | "esac"
         | "declare" | "unset" | "shift" | "exit" | "trap" | "source" | "eval"
         | "echo" | "FROM" | "RUN" | "CMD" | "COPY" | "ADD" | "ENV" | "WORKDIR" | "EXPOSE"
         | "ENTRYPOINT" | "ARG" | "LABEL" | "USER" | "VOLUME" | "HEALTHCHECK"
   )
}

fn is_builtin_type(lang: Lang, word: &str) -> bool {
   if lang == Lang::Sql {
      return matches!(
         word.to_ascii_uppercase().as_str(),
         "INT" | "INTEGER" | "BIGINT" | "SMALLINT" | "TEXT" | "VARCHAR" | "CHAR" | "BOOLEAN"
            | "BOOL" | "JSON" | "JSONB" | "UUID" | "TIMESTAMP" | "TIMESTAMPTZ" | "DATE"
            | "NUMERIC" | "DECIMAL" | "REAL" | "FLOAT" | "DOUBLE" | "BYTEA" | "SERIAL"
      );
   }
   matches!(
      word,
      "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128"
         | "isize" | "f32" | "f64" | "bool" | "char" | "str" | "Self" | "self" | "this" | "super"
         | "string" | "number" | "boolean" | "void" | "never" | "any" | "unknown" | "object"
         | "bigint" | "symbol" | "int" | "uint" | "int8" | "int16" | "int32" | "int64"
         | "uint8" | "uint16" | "uint32" | "uint64" | "float32" | "float64" | "byte" | "rune"
         | "error" | "float" | "double" | "long" | "short" | "unsigned" | "signed" | "auto"
         | "size_t" | "ssize_t" | "uint8_t" | "uint16_t" | "uint32_t" | "uint64_t" | "int32_t"
         | "int64_t" | "dict" | "list" | "tuple" | "set" | "bytes"
   )
}

fn is_screaming_const(word: &str) -> bool {
   word.len() >= 2
      && word.bytes().any(|b| b.is_ascii_uppercase())
      && word
         .bytes()
         .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

const fn is_ident_start(b: u8) -> bool {
   b.is_ascii_alphabetic() || b == b'_'
}

const fn is_ident_continue(b: u8) -> bool {
   b.is_ascii_alphanumeric() || b == b'_'
}

fn next_char_boundary(s: &str, mut idx: usize) -> usize {
   idx += 1;
   while idx < s.len() && !s.is_char_boundary(idx) {
      idx += 1;
   }
   idx.min(s.len())
}

fn next_non_ws_byte(bytes: &[u8], mut i: usize) -> Option<u8> {
   while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
      i += 1;
   }
   bytes.get(i).copied()
}

fn find_byte(bytes: &[u8], start: usize, needle: u8) -> Option<usize> {
   bytes[start..].iter().position(|&b| b == needle).map(|off| start + off)
}

fn find_bytes(bytes: &[u8], start: usize, needle: &[u8]) -> Option<usize> {
   bytes[start..]
      .windows(needle.len())
      .position(|w| w == needle)
      .map(|off| start + off)
}

const fn scan_block_comment(bytes: &[u8], start: usize, nested: bool) -> usize {
   let len = bytes.len();
   let mut i = start + 2;
   let mut depth = 1usize;
   while i + 1 < len {
      if nested && bytes[i] == b'/' && bytes[i + 1] == b'*' {
         depth += 1;
         i += 2;
      } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
         depth -= 1;
         i += 2;
         if depth == 0 {
            return i;
         }
      } else {
         i += 1;
      }
   }
   len
}

const fn scan_quoted(bytes: &[u8], start: usize, quote: u8, allow_newline: bool) -> usize {
   let len = bytes.len();
   let mut i = start + 1;
   while i < len {
      let b = bytes[i];
      if b == b'\\' && i + 1 < len {
         i += 2;
         continue;
      }
      if b == quote {
         return i + 1;
      }
      if !allow_newline && b == b'\n' {
         return i;
      }
      i += 1;
   }
   len
}

const fn scan_rust_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
   let len = bytes.len();
   let mut i = start + 1;
   let mut hashes = 0usize;
   while i < len && bytes[i] == b'#' {
      hashes += 1;
      i += 1;
   }
   if i >= len || bytes[i] != b'"' {
      return None;
   }
   i += 1;
   while i < len {
      if bytes[i] == b'"' {
         let mut matched = 0;
         while matched < hashes && i + 1 + matched < len && bytes[i + 1 + matched] == b'#' {
            matched += 1;
         }
         if matched == hashes {
            return Some(i + 1 + hashes);
         }
      }
      i += 1;
   }
   Some(len)
}

fn is_rust_lifetime(lang: Lang, bytes: &[u8], i: usize) -> bool {
   if lang != Lang::Rust || i + 1 >= bytes.len() || !is_ident_start(bytes[i + 1]) {
      return false;
   }
   // Single-character literal like `'a'` has a closing `'` right after.
   bytes.get(i + 2) != Some(&b'\'')
}

const fn scan_balanced(bytes: &[u8], start: usize, open: u8, close: u8) -> usize {
   let len = bytes.len();
   let mut i = start;
   let mut depth = 0usize;
   while i < len {
      let b = bytes[i];
      if b == b'"' {
         i = scan_quoted(bytes, i, b'"', false);
         continue;
      }
      if b == open {
         depth += 1;
      } else if b == close {
         depth = depth.saturating_sub(1);
         if depth == 0 {
            return i + 1;
         }
      } else if b == b'\n' && depth == 0 {
         return i;
      }
      i += 1;
   }
   len
}

const fn scan_number(bytes: &[u8], start: usize) -> usize {
   let len = bytes.len();
   let mut i = start;
   if i + 1 < len && bytes[i] == b'0' && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O') {
      i += 2;
      while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
         i += 1;
      }
   } else {
      while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
         i += 1;
      }
      if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
         i += 1;
         while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
         }
      }
      if i < len && matches!(bytes[i], b'e' | b'E') {
         i += 1;
         if i < len && matches!(bytes[i], b'+' | b'-') {
            i += 1;
         }
         while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
         }
      }
   }
   // Optional numeric suffix (`u64`, `usize`, `f32`, `n`, `px`, `%`).
   while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'%') {
      i += 1;
   }
   i
}

#[cfg(test)]
mod tests {
   use super::*;

   fn strip_ansi(input: &str) -> String {
      let mut out = String::with_capacity(input.len());
      let bytes = input.as_bytes();
      let mut i = 0;
      while i < bytes.len() {
         if bytes[i] == 0x1B && bytes.get(i + 1) == Some(&b'[') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'm' {
               i += 1;
            }
            if i < bytes.len() {
               i += 1;
            }
         } else {
            let next = next_char_boundary(input, i);
            out.push_str(&input[i..next]);
            i = next;
         }
      }
      out
   }

   #[test]
   fn parse_hex_accepts_rgb_with_or_without_hash() {
      assert_eq!(Rgb::parse_hex("#c678dd"), Some(Rgb(0xC6, 0x78, 0xDD)));
      assert_eq!(Rgb::parse_hex("61AFEF"), Some(Rgb(0x61, 0xAF, 0xEF)));
      assert_eq!(Rgb::parse_hex("#fff"), None);
      assert_eq!(Rgb::parse_hex("zzzzzz"), None);
   }

   #[test]
   fn ansi_output_preserves_exact_source_bytes_across_languages() {
      let config = ThemeConfig::default();
      let samples = [
         (
            "rs",
            "#[derive(Debug)]\npub fn add<'a>(x: &'a str, n: u64) -> Result<usize, ()> {\n   // café comment\n   let raw = r#\"hello \"world\"\"#;\n   println!(\"{raw} {x} {n}\");\n   Ok(42)\n}\n",
         ),
         (
            "tsx",
            "import { useState } from 'react';\n// comment\nexport const MAX_ITEMS = 100;\nexport async function App(): Promise<JSX.Element> {\n  return <div className=\"box\">{`hi ${MAX_ITEMS}`}</div>;\n}\n",
         ),
         (
            "py",
            "@dataclass\ndef greet(name: str = \"mundo\") -> None:\n    \"\"\"doc\"\"\"\n    # hola\n    print(f\"hi {name}\")\n",
         ),
         ("json", "{\"name\": \"venix\", \"count\": 13, \"ok\": true}\n"),
         ("diff", "@@ -1,2 +1,2 @@\n-old line\n+new line\n unchanged\n"),
         ("html", "<!-- note --><div data-id=\"1\">hello</div>"),
         ("sql", "SELECT id, name FROM users WHERE active = TRUE LIMIT 10;"),
         ("sh", "#!/bin/bash\nexport PATH=\"$HOME/.cargo/bin:$PATH\"\necho \"ok\"\n"),
      ];
      for (lang, code) in samples {
         let rendered = render_ansi(lang, code, &config).expect("supported language");
         assert!(rendered.contains("\x1b["), "expected ANSI escapes for {lang}");
         assert_eq!(strip_ansi(&rendered), code, "plain text mismatch for {lang}");
      }
   }

   #[test]
   fn italic_comments_and_bold_keywords_emit_sgr_flags() {
      let config = ThemeConfig {
         palette:         Palette::preset("catppuccin-mocha").unwrap(),
         italic_comments: true,
         bold_keywords:   true,
         max_bytes:       DEFAULT_MAX_BYTES,
      };
      let rendered = render_ansi("ts", "// note\nreturn 1;", &config).unwrap();
      assert!(rendered.contains("\x1b[3;38;2;108;112;134m// note"));
      assert!(rendered.contains("\x1b[1;38;2;203;166;247mreturn"));
   }

   #[test]
   fn unknown_language_returns_none() {
      let config = ThemeConfig::default();
      assert!(render_ansi("brainfuck", "+++.", &config).is_none());
   }

   #[test]
   fn highlight_lines_splits_multiline_code_losslessly() {
      let code = "const x = 1;\n/* multi\nline */\nreturn x;";
      let lines = highlight_lines("ts", code).expect("ts supported");
      assert_eq!(lines.len(), 4);
      let joined = lines
         .iter()
         .map(|line| line.iter().map(|s| s.text).collect::<String>())
         .collect::<Vec<_>>()
         .join("\n");
      assert_eq!(joined, code);
   }
}
