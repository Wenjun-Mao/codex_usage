import { calendarDate, calendarDay, reportZone } from "./reportCalendar";
import * as vscode from "vscode";
import type { CustomDateRange } from "./types";

export async function selectCustomRange(selected?: CustomDateRange, timezone?: string): Promise<CustomDateRange | undefined> {
  const today = calendarDay(new Date(), reportZone(timezone));
  const current = selected || latestSevenDays(today);
  const startDate = await vscode.window.showInputBox({
    title: "Custom usage range: start date",
    prompt: "Enter an inclusive local calendar date (YYYY-MM-DD).",
    value: current.startDate,
    validateInput: (value) => validateCalendarDate(value, today),
  });
  if (startDate === undefined) return undefined;
  const endDate = await vscode.window.showInputBox({
    title: "Custom usage range: end date",
    prompt: "Enter an inclusive local calendar date (YYYY-MM-DD).",
    value: current.endDate,
    validateInput: (value) => {
      const validation = validateCalendarDate(value, today);
      return validation || (value < startDate ? "End date must be on or after the start date." : undefined);
    },
  });
  if (endDate === undefined) return undefined;
  return { startDate, endDate };
}

function latestSevenDays(today: string): CustomDateRange {
  const start = new Date(today + "T00:00:00Z");
  start.setUTCDate(start.getUTCDate() - 6);
  return { startDate: start.toISOString().slice(0, 10), endDate: today };
}

function validateCalendarDate(value: string, today: string): string | undefined {
  if (!calendarDate(value)) {
    return "Enter a valid YYYY-MM-DD calendar date.";
  }
  return value > today ? "Custom ranges cannot include future dates." : undefined;
}
