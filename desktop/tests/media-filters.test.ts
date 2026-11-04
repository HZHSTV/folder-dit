import assert from "node:assert/strict";
import test from "node:test";
import { activeFilterCount, emptyMediaFilters, filterValidationError } from "../renderer/mediaFilters";

test("empty and zero-bound search criteria remain distinct and defaults are isolated", () => {
  const empty = emptyMediaFilters();
  const filtered = emptyMediaFilters();
  filtered.advanced.durationMin = 0;
  filtered.advanced.frameRateMax = 0;
  filtered.advanced.mediaType = "video";
  filtered.query = "   ";
  assert.equal(activeFilterCount(filtered), 3);
  assert.equal(activeFilterCount(empty), 0);
  assert.equal(empty.advanced.durationMin, null);
  assert.equal(filterValidationError(filtered), null);
});

test("search refuses inverted, negative and nonfinite ranges but permits inclusive exact matches", () => {
  for (const [minimum, maximum] of [["durationMin", "durationMax"], ["frameRateMin", "frameRateMax"]] as const) {
    const filters = emptyMediaFilters();
    filters.advanced[minimum] = 24;
    filters.advanced[maximum] = 24;
    assert.equal(filterValidationError(filters), null);
    filters.advanced[maximum] = 23.976;
    assert.ok(filterValidationError(filters));
    filters.advanced[minimum] = -1;
    assert.ok(filterValidationError(filters));
    filters.advanced[minimum] = Infinity;
    assert.ok(filterValidationError(filters));
    filters.advanced[minimum] = null;
    filters.advanced[maximum] = NaN;
    assert.ok(filterValidationError(filters));
  }
});

test("search validates dates before applying a full draft", () => {
  const filters = emptyMediaFilters();
  filters.dateFrom = "20260229";
  assert.ok(filterValidationError(filters));
  filters.dateFrom = "20240229";
  filters.dateTo = "20240228";
  assert.ok(filterValidationError(filters));
  filters.dateTo = "20240229";
  assert.equal(filterValidationError(filters), null);
  assert.equal(activeFilterCount(filters), 1);
});
