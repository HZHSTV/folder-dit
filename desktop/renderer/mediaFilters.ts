import type { FilterCriteria, FilterExpression, MediaFilters } from "../shared/protocol";
import { validDate } from "./format";

export function emptyMediaFilters(): MediaFilters {
  return { query: "", tagQuery: "", dateFrom: "", dateTo: "", advanced: {
    mediaType: "all", durationMin: null, durationMax: null, durationMinExclusive: false, durationMaxExclusive: false, resolution: "all",
    frameRateMin: null, frameRateMax: null, frameRateMinExclusive: false, frameRateMaxExclusive: false,
    videoCodec: "", audio: "all", classification: "all",
  } };
}

export function activeFilterCount(filters: MediaFilters): number {
  if (filters.expression) {
    function count(expression: FilterExpression): number {
      if (expression.op === "filter") return Math.max(1, countCriteria(expression.filters));
      if (expression.op === "not") return count(expression.expr);
      return expression.children.reduce((total, child) => total + count(child), 0);
    }
    return count(filters.expression);
  }
  return countCriteria(filters);
}

function countCriteria(filters: FilterCriteria): number {
  const a = filters.advanced;
  return [filters.query.trim(), filters.tagQuery.trim(), filters.dateFrom || filters.dateTo,
    a.mediaType !== "all", a.durationMin !== null || a.durationMax !== null,
    a.resolution !== "all", a.frameRateMin !== null || a.frameRateMax !== null,
    a.videoCodec.trim(), a.audio !== "all", a.classification !== "all"].filter(Boolean).length;
}

/** Reject incomplete ranges before sending the entire draft to the controller. */
export function filterValidationError(filters: MediaFilters): string | null {
  if ((filters.dateFrom && !validDate(filters.dateFrom)) || (filters.dateTo && !validDate(filters.dateTo)))
    return "日期请使用有效的 YYYYMMDD 格式";
  if (filters.dateFrom && filters.dateTo && filters.dateFrom > filters.dateTo) return "起始日期不能晚于结束日期";
  const a = filters.advanced;
  for (const [minimum, maximum, error] of [
    [a.durationMin, a.durationMax, "时长筛选范围必须为非负数，且最小值不能大于最大值"],
    [a.frameRateMin, a.frameRateMax, "帧率筛选范围必须为非负数，且最小值不能大于最大值"],
  ] as const) {
    if ([minimum, maximum].some((value) => value !== null && (!Number.isFinite(value) || value < 0)) ||
      (minimum !== null && maximum !== null && minimum > maximum)) return error;
  }
  return null;
}
