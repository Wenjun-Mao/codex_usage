// The collector's selected calendar can differ from the extension host's.
export function reportZone(timezone?: string): string | undefined {
  if (!timezone) return undefined;
  try {
    return new Intl.DateTimeFormat("en-US", { timeZone: timezone }).resolvedOptions().timeZone;
  } catch {
    return undefined;
  }
}

export function calendarDay(date: Date, timeZone?: string): string {
  const fields = new Intl.DateTimeFormat("en-US", {
    timeZone, year: "numeric", month: "2-digit", day: "2-digit",
  }).formatToParts(date);
  const part = (key: string) => fields.find(p => p.type === key)!.value;
  return [part("year").padStart(4, "0"), part("month"), part("day")].join("-");
}

export function calendarDate(value: unknown): value is string {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}$/u.test(value) || value.startsWith("0000-")) return false;
  // Date.parse alone normalizes e.g. February 29 of a non-leap year.
  const parsed = new Date(value + "T00:00:00Z");
  return Number.isFinite(parsed.getTime()) && parsed.toISOString().slice(0, 10) === value;
}

export function reportStamp(date: Date, timezone?: string): string {
  return date.toLocaleString(undefined, { timeZone: reportZone(timezone) });
}
