// ShikiCodeblocks for Discord Phoenix (via Sunbird's `setCodeHighlightTheme` hook).
// Supports 10 built-in Shiki palettes, italic comments, bold keywords, and optional
// per-scope hex color overrides (`{"keyword":"#ff79c6","string":"#98c379"}`).

const THEME_OPTIONS: ReadonlyArray<{ label: string; value: string }> = [
  { label: "One Dark Pro", value: "one-dark-pro" },
  { label: "Catppuccin Mocha", value: "catppuccin-mocha" },
  { label: "Tokyo Night", value: "tokyo-night" },
  { label: "GitHub Dark", value: "github-dark" },
  { label: "Dracula", value: "dracula" },
  { label: "Nord", value: "nord" },
  { label: "Gruvbox Dark", value: "gruvbox-dark" },
  { label: "Rosé Pine", value: "rose-pine" },
  { label: "Vesper", value: "vesper" },
  { label: "Ayu Dark", value: "ayu-dark" },
];

const VALID_THEMES = new Set(THEME_OPTIONS.map((opt) => opt.value));

function parseColorOverrides(raw: string): Record<string, string> | undefined {
  const trimmed = raw.trim();
  if (!trimmed) return undefined;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return undefined;
    }
    const out: Record<string, string> = {};
    let count = 0;
    for (const [scope, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (typeof value === "string" && /^#?[0-9a-fA-F]{6}$/.test(value.trim())) {
        out[scope] = value.trim();
        count += 1;
      }
    }
    return count > 0 ? out : undefined;
  } catch {
    return undefined;
  }
}

let releaseTheme: Phoenix.Remover | null = null;

function applyTheme(): void {
  if (releaseTheme) {
    releaseTheme();
    releaseTheme = null;
  }
  if (typeof phoenix.ui.setCodeHighlightTheme !== "function") {
    return;
  }
  const theme = VALID_THEMES.has(settings.theme) ? settings.theme : "one-dark-pro";
  const colors = parseColorOverrides(settings.customColors);
  releaseTheme = phoenix.ui.setCodeHighlightTheme({
    theme,
    italicComments: settings.italicComments,
    boldKeywords: settings.boldKeywords,
    ...(colors ? { colors } : {}),
  });
}

const settings = phoenix.settings.define({
  theme: {
    type: "select",
    title: "Shiki theme",
    description: "Truecolor syntax palette applied to chat codeblocks.",
    default: "one-dark-pro",
    options: [...THEME_OPTIONS],
    onChange: () => applyTheme(),
  },
  italicComments: {
    type: "switch",
    title: "Italic comments",
    description: "Render code comments in italics.",
    default: true,
    onChange: () => applyTheme(),
  },
  boldKeywords: {
    type: "switch",
    title: "Bold keywords",
    description: "Render language keywords in bold.",
    default: false,
    onChange: () => applyTheme(),
  },
  customColors: {
    type: "text",
    title: "Custom scope colors (JSON)",
    description:
      'Optional JSON overrides, e.g. {"keyword":"#ff79c6","string":"#a6e3a1"} (scopes: plain, comment, keyword, string, number, function, type, attribute, operator, punctuation, constant, diff_add, diff_del, diff_hunk).',
    default: "",
    onChange: () => applyTheme(),
  },
});

applyTheme();

phoenix.onUnload(() => {
  if (releaseTheme) {
    releaseTheme();
    releaseTheme = null;
  }
});
