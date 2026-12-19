import { useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { ToolDef } from '../contracts';
import { Button, Panel, Slider } from '../design';
import type { ToolValues } from './history';
import type { NoseEditorState } from './useNoseEditor';
import styles from './ToolPanel.module.css';

interface Props {
  state: NoseEditorState; values: ToolValues;
  onChange(values: ToolValues, options: { commit: boolean }): void;
  onToolFocus?(tool: string): void; cameraFollow: boolean; onCameraFollowChange(value: boolean): void;
  canUndo: boolean; canRedo: boolean; onUndo(): void; onRedo(): void;
}

const names: Readonly<Record<string, string>> = { dorsal_hump: 'dorsal_hump', tip_projection: 'tip_projection', tip_rotation: 'tip_rotation', alar_width: 'alar_width', bridge_width: 'bridge_width', nose_length: 'nose_length' };

function ToolRow({ tool, values, onChange, onToolFocus }: Pick<Props, 'values' | 'onChange' | 'onToolFocus'> & { tool: ToolDef }) {
  const { t } = useTranslation();
  const value = values[tool.name] ?? 0;
  const unit = tool.unit === 'deg' ? '°' : 'mm';
  const step = tool.unit === 'deg' ? 0.5 : 0.1;
  const name = names[tool.name] ? t(`nose.tools.${names[tool.name]}`) : tool.name;
  const [draft, setDraft] = useState<string | null>(null);
  const dragging = useRef(false);
  const lastValue = useRef(value);
  lastValue.current = value;
  function change(next: number, shouldCommit: boolean) {
    lastValue.current = next;
    onChange({ ...values, [tool.name]: next }, { commit: shouldCommit });
  }
  function finishNumber() {
    if (draft !== null && draft.trim() !== '' && Number.isFinite(Number(draft))) change(Math.max(tool.min, Math.min(tool.max, Number(draft))), true);
    setDraft(null);
  }
  return <div className={styles.row}>
    <Slider label={name} unit={tool.unit} min={tool.min} max={tool.max} step={step} value={value}
      onFocus={() => onToolFocus?.(tool.name)}
      onPointerDown={() => { dragging.current = true; onToolFocus?.(tool.name); }}
      onPointerUp={() => { if (dragging.current) { dragging.current = false; change(lastValue.current, true); } }}
      onPointerCancel={() => { if (dragging.current) { dragging.current = false; change(lastValue.current, true); } }}
      onChange={(next) => change(next, !dragging.current)} />
    <div className={styles.rowControls}>
      <input type="number" aria-label={t('nose.valueLabel', { name })} aria-valuetext={`${value} ${unit}`} min={tool.min} max={tool.max} step={step} value={draft ?? value}
        onChange={(event) => setDraft(event.currentTarget.value)} onBlur={finishNumber}
        onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); finishNumber(); event.currentTarget.blur(); } }} />
      <span aria-hidden="true">{unit}</span>
      <Button variant="ghost" aria-label={t('nose.resetTool', { name })} disabled={value === 0} onClick={() => { setDraft(null); change(0, true); }}>{t('nose.reset')}</Button>
    </div>
  </div>;
}

export function ToolPanel({ state, values, onChange, onToolFocus, cameraFollow, onCameraFollowChange, canUndo, canRedo, onUndo, onRedo }: Props) {
  const { t } = useTranslation();
  const ready = state.status === 'ready';
  return <Panel title={t('nose.title')} className={styles.panel}>
    <div className={styles.actions}>
      <Button variant="secondary" aria-label={t('nose.undo')} disabled={!ready || !canUndo} onClick={onUndo}>{t('nose.undo')}</Button>
      <Button variant="secondary" aria-label={t('nose.redo')} disabled={!ready || !canRedo} onClick={onRedo}>{t('nose.redo')}</Button>
      <Button variant="secondary" aria-label={t('nose.resetAll')} disabled={!ready || !Object.values(values).some((value) => value !== 0)} onClick={() => onChange({}, { commit: true })}>{t('nose.resetAll')}</Button>
    </div>
    <label className={styles.follow}><input type="checkbox" checked={cameraFollow} onChange={(event) => onCameraFollowChange(event.currentTarget.checked)} />{t('nose.cameraFollow')}</label>
    {state.status === 'ready' ? <div className={styles.tools}>{state.tools.map((tool) => <ToolRow key={tool.name} tool={tool} values={values} onChange={onChange} onToolFocus={onToolFocus} />)}</div> : <p role="status">{t(`nose.unavailable.${state.reason}`)}</p>}
  </Panel>;
}
