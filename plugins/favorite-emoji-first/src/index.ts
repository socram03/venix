function parseFavorites(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[\n,]+/)) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const key = trimmed.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(trimmed);
  }
  return out;
}

let removeRegistration: Phoenix.Remover | null = null;

function syncFavorites(raw: string): void {
  removeRegistration?.();
  removeRegistration = null;
  const names = parseFavorites(raw);
  if (names.length === 0) return;
  if (!phoenix.ui.setFavoriteEmojis) {
    phoenix.log.warn(
      "favorite-emoji-first: setFavoriteEmojis is unavailable on this Sunbird runtime",
    );
    return;
  }
  removeRegistration = phoenix.ui.setFavoriteEmojis(names);
}

const settings = phoenix.settings.define({
  favorites: {
    type: "text",
    multiline: true,
    title: "Favorite emojis",
    description:
      "Emoji names or custom markup (one per line or comma-separated, e.g. pepeHands, :fire:, <:clippy:123>)",
    default: "",
    onChange(value) {
      syncFavorites(value);
    },
  },
});

syncFavorites(settings.favorites);

phoenix.onUnload(() => {
  removeRegistration?.();
  removeRegistration = null;
});
