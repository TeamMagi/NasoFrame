import type { ToolDef, ToolEdit } from '../contracts';

export type ToolValues = Readonly<Record<string, number>>;
export interface History { readonly present: ToolValues; readonly canUndo: boolean; readonly canRedo: boolean }
interface HistoryState extends History { readonly past: readonly ToolValues[]; readonly future: readonly ToolValues[]; readonly limit: number }

function make(past: readonly ToolValues[], present: ToolValues, future: readonly ToolValues[], limit: number): HistoryState {
  return { past, present, future, limit, canUndo: past.length > 0, canRedo: future.length > 0 };
}
function unpack(history: History): HistoryState {
  if ('past' in history && 'future' in history && 'limit' in history && Array.isArray(history.past) && Array.isArray(history.future) && typeof history.limit === 'number') return { ...history, past: history.past, future: history.future, limit: history.limit };
  throw new Error('Geçersiz geçmiş');
}
export function createHistory(initial: ToolValues, limit = 100): History { return make([], { ...initial }, [], Math.max(0, Math.floor(limit))); }
export function commit(history: History, next: ToolValues): History {
  const h = unpack(history);
  const keys = new Set([...Object.keys(h.present), ...Object.keys(next)]);
  if ([...keys].every((key) => (h.present[key] ?? 0) === (next[key] ?? 0))) return history;
  return make(h.limit === 0 ? [] : [...h.past, h.present].slice(-h.limit), { ...next }, [], h.limit);
}
export function undo(history: History): History {
  const h = unpack(history); const previous = h.past.at(-1);
  return previous ? make(h.past.slice(0, -1), previous, [h.present, ...h.future], h.limit) : history;
}
export function redo(history: History): History {
  const h = unpack(history); const next = h.future[0];
  return next ? make([...h.past, h.present], next, h.future.slice(1), h.limit) : history;
}
export function toEdits(tools: readonly ToolDef[], values: ToolValues): ToolEdit[] {
  return tools.flatMap((tool) => { const value = values[tool.name] ?? 0; return value === 0 ? [] : [{ tool: tool.name, value }]; });
}
