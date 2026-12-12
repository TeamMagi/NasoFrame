import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { RouterProvider } from 'react-router';
import { ApiProvider } from './api/ApiContext';
import { router } from './app/router';
import { initI18n } from './i18n';
import './design/tokens.css';
import './design/global.css';

async function bootstrap() {
  const root = document.getElementById('root');
  if (!root) return;
  try {
    await initI18n();
  } catch (error) {
    console.error('Uygulama başlatılamadı.', error);
    root.textContent = 'Uygulama başlatılamadı.';
    return;
  }
  createRoot(root).render(<StrictMode><ApiProvider><RouterProvider router={router} /></ApiProvider></StrictMode>);
}

void bootstrap();
