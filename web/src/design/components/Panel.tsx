import { useId } from 'react';
import type { HTMLAttributes } from 'react';
import styles from './Panel.module.css';

export type PanelProps = HTMLAttributes<HTMLElement> & { title: string };

export function Panel({ title, children, className = '', ...props }: PanelProps) {
  const titleId = useId();
  return <section {...props} className={`${styles.panel} ${className}`} aria-labelledby={titleId}>
    <h2 id={titleId} className={styles.title}>{title}</h2>{children}
  </section>;
}
