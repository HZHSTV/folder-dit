import { useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from "react";
import { AutoComplete, Input, type InputRef } from "antd";
import { SearchOutlined } from "@ant-design/icons";
import type { TagRule } from "../../shared/protocol";
import { MAX_SEARCH_LENGTH } from "../mediaSearch";
import { suggestSearch, type SearchSuggestion } from "../searchSuggestions";
import { useI18n } from "../i18n";
import { namedListbox } from "./NamedSelect";
import { SearchChips } from "./SearchChips";

export interface SearchQueryFieldHandle {
  reset(caret?: number, closeSuggestions?: boolean): void;
  hasFocus(): boolean;
}

interface Props {
  ref?: Ref<SearchQueryFieldHandle>;
  value: string;
  rules: TagRule[];
  rulesRevision: string;
  label: string;
  placeholder: string;
  invalid: boolean;
  errorId: string;
  active?: boolean;
  busy?: boolean;
  onChange: (value: string) => void;
  onApply: () => void;
}

export function SearchQueryField({ ref, value: draft, rules, rulesRevision, label: searchLabel, placeholder,
  invalid, errorId, active = true, busy = false, onChange, onApply }: Props) {
  const { t } = useI18n();
  const input = useRef<InputRef>(null);
  const [caret, setCaret] = useState(draft.length);
  const [suggestOpen, setSuggestOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  const [selectionVersion, setSelectionVersion] = useState(0);
  const pendingCompletion = useRef<{ caret: number; selectionEnd?: number; continueCompletion: boolean } | null>(null);
  const continueAfterSelection = useRef(false);
  const canSuggest = active && !busy && suggestOpen;
  // Playback polls recreate the rules array. The revision tracks actual rule edits.
  const suggestions = useMemo(() => canSuggest ? suggestSearch(draft, caret, rules) : [], [canSuggest, draft, caret, rulesRevision]);
  const showSuggestions = suggestions.length > 0;
  const showChips = !editing && draft.trim().length > 0;
  function reset(nextCaret?: number, closeSuggestions = true) {
    if (closeSuggestions) {
      continueAfterSelection.current = false;
      pendingCompletion.current = null;
      setSuggestOpen(false);
    }
    if (nextCaret !== undefined) setCaret(nextCaret);
  }
  useImperativeHandle(ref, () => ({ reset, hasFocus: () => document.activeElement === input.current?.input }), []);
  useLayoutEffect(() => {
    if (!active) { reset(); setEditing(false); }
  }, [active]);
  useLayoutEffect(() => {
    const completion = pendingCompletion.current;
    if (!completion) return;
    // Ant finishes closing the selected option and restoring its input after
    // this render. Restore the caret and next menu after that selection cycle.
    const frame = requestAnimationFrame(() => {
      if (pendingCompletion.current !== completion) return;
      pendingCompletion.current = null;
      input.current?.focus({ preventScroll: true });
      input.current?.input?.setSelectionRange(completion.caret, completion.selectionEnd ?? completion.caret);
      setCaret(completion.caret);
      setSuggestOpen(completion.continueCompletion);
    });
    return () => cancelAnimationFrame(frame);
  }, [draft, caret, selectionVersion]);

  function editChip(start: number, end: number) {
    if (!active || busy) return;
    continueAfterSelection.current = false;
    pendingCompletion.current = { caret: start, selectionEnd: end, continueCompletion: false };
    setSuggestOpen(false);
    setCaret(start);
    // Re-selecting the same chip must also restore focus and its full range.
    setSelectionVersion((version) => version + 1);
  }

  function cancelPendingSelection() {
    pendingCompletion.current = null;
    // Ant's pending automatic close is separate: typing may still need the
    // updated value menu, so let that close consume its existing one-shot guard.
  }
  function change(value: string) {
    if (!active || busy) return;
    cancelPendingSelection();
    onChange(value);
    setCaret(input.current?.input?.selectionStart ?? value.length);
    setSuggestOpen(true);
  }
  return <div className={`media-search-field${showChips ? " media-search-field-chips" : ""}`}>
    <AutoComplete popupRender={namedListbox(searchLabel)} value={draft} onChange={change} defaultActiveFirstOption
      open={showSuggestions} onOpenChange={(open) => {
        if (!open) {
          // Select delays its automatic close until a later task. Consume
          // that one close when a qualifier needs its next value menu.
          setSuggestOpen(continueAfterSelection.current);
          continueAfterSelection.current = false;
        }
      }}
      onFocus={() => { setEditing(true); setSuggestOpen(active); }} onBlur={() => {
        setEditing(false);
        continueAfterSelection.current = false;
        pendingCompletion.current = null;
        setSuggestOpen(false);
      }}
      options={suggestions.map((suggestion) => ({ value: suggestion.value, completion: suggestion,
        label: <div className="search-suggestion"><span>{suggestion.label}</span>
          <small>{suggestion.hintKey ? t(suggestion.hintKey) : suggestion.context}</small></div> }))}
      onSelect={(value, option) => {
        const suggestion = option.completion as SearchSuggestion | undefined;
        if (!suggestion || !active || busy) return;
        change(value);
        continueAfterSelection.current = suggestion.continueCompletion;
        pendingCompletion.current = suggestion;
        setCaret(suggestion.caret);
        setSuggestOpen(suggestion.continueCompletion);
      }}>
      <Input ref={input} prefix={<SearchOutlined />} placeholder={placeholder}
        aria-label={searchLabel} aria-invalid={invalid}
        aria-describedby={invalid ? errorId : undefined} readOnly={busy} maxLength={MAX_SEARCH_LENGTH}
        onSelect={(event) => setCaret(event.currentTarget.selectionStart ?? draft.length)}
        onPointerDown={cancelPendingSelection}
        onKeyDown={(event) => {
          // User input supersedes a deferred autocomplete selection. Do not
          // cancel on select events: setSelectionRange also dispatches them.
          cancelPendingSelection();
          if (event.key === "Enter" && event.nativeEvent.isComposing) {
            event.preventDefault();
            event.stopPropagation();
            return;
          }
          if (event.key === "Escape") {
            continueAfterSelection.current = false;
            setSuggestOpen(false);
            if (!showSuggestions) input.current?.blur();
          }
        }}
        onPressEnter={(event) => {
          if (event.nativeEvent.isComposing) return;
          event.preventDefault();
          if (!showSuggestions && active) onApply();
        }} />
    </AutoComplete>
    {showChips && <SearchChips query={draft} disabled={busy} invalid={invalid} onEdit={editChip} />}
  </div>;
}
