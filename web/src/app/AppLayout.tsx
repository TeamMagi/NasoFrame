import { useEffect, useId } from 'react';
import { NavLink, Outlet } from 'react-router';
import { useTranslation } from 'react-i18next';
import styles from './AppLayout.module.css';

const navigation = [
  { to: '/yukleme', key: 'upload' },
  { to: '/cihazlar', key: 'devices' },
  { to: '/isler', key: 'jobs' },
  { to: '/goruntuleyici', key: 'viewer' },
  { to: '/hastalar', key: 'patients' },
] as const;

export function AppLayout() {
  const { t, i18n } = useTranslation();
  const languageId = useId();
  useEffect(() => { document.documentElement.lang = i18n.resolvedLanguage ?? 'tr'; }, [i18n.resolvedLanguage]);

  return (
    <div className={styles.layout}>
      <a className={styles.skipLink} href="#main-content">{t('app.skipToContent')}</a>
      <header className={styles.header}>
        <div><strong className={styles.brand}>{t('app.name')}</strong><span className={styles.subtitle}>{t('app.subtitle')}</span></div>
        <div className={styles.language}>
          <label htmlFor={languageId}>{t('app.language')}</label>
          <select id={languageId} value={i18n.resolvedLanguage ?? 'tr'} onChange={(event) => { void i18n.changeLanguage(event.target.value); }}>
            <option value="tr">{t('app.turkish')}</option>
            <option value="en">{t('app.english')}</option>
          </select>
        </div>
      </header>
      <nav className={styles.navigation} aria-label={t('app.navigation')}>
        {navigation.map(({ to, key }) => <NavLink key={to} to={to} className={({ isActive }) => isActive ? `${styles.link} ${styles.active}` : styles.link}>{t(`pages.${key}.title`)}</NavLink>)}
      </nav>
      <main id="main-content" className={styles.main} tabIndex={-1}><Outlet /></main>
    </div>
  );
}
