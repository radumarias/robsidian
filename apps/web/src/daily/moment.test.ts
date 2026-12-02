import { describe, expect, it } from "vitest";
import { formatMoment, isoWeek, localeWeek } from "./moment.ts";

const d = new Date(2026, 11, 2, 15, 4, 9); // Wednesday 2 December 2026, 15:04:09

describe("formatMoment", () => {
  it("formats the default date and time formats", () => {
    expect(formatMoment(d, "YYYY-MM-DD")).toBe("2026-12-02");
    expect(formatMoment(d, "HH:mm")).toBe("15:04");
  });
  it("knows the year, month and day tokens", () => {
    expect(formatMoment(d, "YY M D")).toBe("26 12 2");
    expect(formatMoment(d, "MMM MMMM")).toBe("Dec December");
    expect(formatMoment(d, "ddd dddd")).toBe("Wed Wednesday");
    expect(formatMoment(d, "Do")).toBe("2nd");
  });
  it("knows the time tokens", () => {
    expect(formatMoment(d, "H:mm:ss A")).toBe("15:04:09 PM");
    expect(formatMoment(d, "h:mm a")).toBe("3:04 pm");
    expect(formatMoment(new Date(2026, 0, 1, 0, 5), "hh:mm A")).toBe("12:05 AM");
  });
  it("gives ordinals", () => {
    const ord = (day: number) => formatMoment(new Date(2026, 0, day), "Do");
    expect([1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 30, 31].map(ord)).toEqual(["1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "23rd", "30th", "31st"]);
  });
  it("copies [literal] text and keeps other characters", () => {
    expect(formatMoment(d, "[Week] W [of] YYYY")).toBe("Week 49 of 2026");
    expect(formatMoment(d, "YYYY/MM/[DD]/ddd")).toBe("2026/12/DD/Wed");
    expect(formatMoment(d, "YYYY-MM-DD dddd")).toBe("2026-12-02 Wednesday");
    expect(formatMoment(d, "[]")).toBe("");
  });
  it("numbers ISO weeks (Monday start, week 1 holds the first Thursday)", () => {
    expect(isoWeek(new Date(2026, 0, 1))).toBe(1); // Thursday
    expect(isoWeek(new Date(2021, 0, 3))).toBe(53); // Sunday of 2020's last week
    expect(isoWeek(new Date(2024, 11, 30))).toBe(1); // Monday, week 1 of 2025
    expect(formatMoment(new Date(2026, 0, 5), "WW")).toBe("02");
  });
  it("numbers locale weeks (Sunday start, week 1 holds January 1st)", () => {
    expect(localeWeek(new Date(2026, 0, 1))).toBe(1);
    expect(localeWeek(new Date(2026, 0, 3))).toBe(1); // Saturday
    expect(localeWeek(new Date(2026, 0, 4))).toBe(2); // Sunday
    expect(localeWeek(new Date(2026, 11, 26))).toBe(52);
    expect(localeWeek(new Date(2026, 11, 31))).toBe(1); // its Saturday is in 2027
    expect(formatMoment(new Date(2026, 0, 4), "ww")).toBe("02");
  });
});
