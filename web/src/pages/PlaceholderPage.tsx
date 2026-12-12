import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Panel } from '../design';

type PageName = 'upload' | 'jobs' | 'viewer' | 'patients' | 'notFound';

export function PlaceholderPage({ page, children }: { page: PageName; children?: ReactNode }) {
  const { t } = useTranslation();
  return <section>
    <h1>{t(`pages.${page}.title`)}</h1>
    <p>{t(`pages.${page}.description`)}</p>
    <Panel title={t(`pages.${page}.task`)}>{children}</Panel>
  </section>;
}
