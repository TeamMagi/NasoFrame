import { useId } from 'react';
import type { InputHTMLAttributes } from 'react';
import styles from './Slider.module.css';

export type SliderProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'type' | 'value' | 'onChange' | 'min' | 'max' | 'step' | 'aria-valuetext'> & {
  label: string;
  unit: 'mm' | 'deg' | '%';
  min: number;
  max: number;
  step: number;
  value: number;
  onChange: (value: number) => void;
};

export function Slider({ label, unit, value, onChange, min, max, step, id, className = '', ...props }: SliderProps) {
  const generatedId = useId();
  const inputId = id ?? generatedId;
  const valueText = `${value} ${unit === 'deg' ? '°' : unit}`;
  return <div className={`${styles.slider} ${className}`}>
    <div className={styles.heading}><label htmlFor={inputId}>{label}</label><output htmlFor={inputId}>{valueText}</output></div>
    <input {...props} id={inputId} type="range" min={min} max={max} step={step} value={value} aria-valuetext={valueText} onChange={(event) => onChange(event.currentTarget.valueAsNumber)} />
  </div>;
}
