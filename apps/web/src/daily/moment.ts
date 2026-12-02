// A subset of Moment.js's format tokens, which is what Obsidian's daily notes and templates use
// for their date formats. English names, Gregorian calendar, the browser's local time.
// Supported: YYYY YY, MMMM MMM MM M, DD D Do, dddd ddd d, HH H hh h, mm m, ss s, A a,
// W WW (ISO week), w ww (week of the year, weeks start on Sunday), and [literal] escapes.

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

const pad = (n: number, width = 2): string => String(n).padStart(width, "0");

function ordinal(n: number): string {
  const rem = n % 100;
  if (rem >= 11 && rem <= 13) return `${n}th`;
  return `${n}${["th", "st", "nd", "rd"][n % 10 > 3 ? 0 : n % 10]}`;
}

const DAY_MS = 86_400_000;
/** Midnight UTC of the date's calendar day, so day arithmetic ignores daylight saving. */
const dayNumber = (d: Date): number => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / DAY_MS;

/** The ISO 8601 week number: weeks start on Monday, week 1 holds the year's first Thursday. */
export function isoWeek(d: Date): number {
  const n = dayNumber(d);
  const weekday = (new Date(n * DAY_MS).getUTCDay() + 6) % 7; // Monday = 0
  const thursday = n - weekday + 3;
  const year = new Date(thursday * DAY_MS).getUTCFullYear();
  return Math.floor((thursday - Date.UTC(year, 0, 1) / DAY_MS) / 7) + 1;
}

/** The English-locale week of the year: weeks start on Sunday, week 1 holds January 1st. */
export function localeWeek(d: Date): number {
  const n = dayNumber(d);
  const weekday = new Date(n * DAY_MS).getUTCDay(); // Sunday = 0
  const saturday = n - weekday + 6;
  const year = new Date(saturday * DAY_MS).getUTCFullYear();
  const jan1 = Date.UTC(year, 0, 1) / DAY_MS;
  const firstSaturday = jan1 + ((6 - new Date(jan1 * DAY_MS).getUTCDay() + 7) % 7);
  return Math.floor((saturday - firstSaturday) / 7) + 1;
}

const TOKEN = /\[([^\]]*)\]|YYYY|YY|MMMM|MMM|MM|M|DD|Do|D|dddd|ddd|d|HH|H|hh|h|mm|m|ss|s|WW|W|ww|w|A|a/g;

const TOKENS: Record<string, (d: Date) => string> = {
  YYYY: (d) => pad(d.getFullYear(), 4),
  YY: (d) => pad(d.getFullYear() % 100),
  MMMM: (d) => MONTHS[d.getMonth()]!,
  MMM: (d) => MONTHS[d.getMonth()]!.slice(0, 3),
  MM: (d) => pad(d.getMonth() + 1),
  M: (d) => String(d.getMonth() + 1),
  DD: (d) => pad(d.getDate()),
  Do: (d) => ordinal(d.getDate()),
  D: (d) => String(d.getDate()),
  dddd: (d) => DAYS[d.getDay()]!,
  ddd: (d) => DAYS[d.getDay()]!.slice(0, 3),
  d: (d) => String(d.getDay()),
  HH: (d) => pad(d.getHours()),
  H: (d) => String(d.getHours()),
  hh: (d) => pad(d.getHours() % 12 || 12),
  h: (d) => String(d.getHours() % 12 || 12),
  mm: (d) => pad(d.getMinutes()),
  m: (d) => String(d.getMinutes()),
  ss: (d) => pad(d.getSeconds()),
  s: (d) => String(d.getSeconds()),
  WW: (d) => pad(isoWeek(d)),
  W: (d) => String(isoWeek(d)),
  ww: (d) => pad(localeWeek(d)),
  w: (d) => String(localeWeek(d)),
  A: (d) => (d.getHours() < 12 ? "AM" : "PM"),
  a: (d) => (d.getHours() < 12 ? "am" : "pm"),
};

/** Format `date` the way `moment(date).format(format)` does. `[text]` is copied as it is. */
export function formatMoment(date: Date, format: string): string {
  return format.replace(TOKEN, (match, literal: string | undefined) => (literal !== undefined ? literal : TOKENS[match]!(date)));
}
