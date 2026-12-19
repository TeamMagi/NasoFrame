import { lazy, Suspense } from 'react';
import { useTranslation } from 'react-i18next';
import { createHashRouter, Navigate } from 'react-router';
import type { RouteObject } from 'react-router';
import { AppLayout } from './AppLayout';
import { UploadPage } from '../pages/UploadPage';
import { JobsPage } from '../pages/JobsPage';
import { PatientsPage } from '../pages/PatientsPage';
import { NotFoundPage } from '../pages/NotFoundPage';
import { DevicesPage } from '../pages/DevicesPage';

const ViewerPage = lazy(() => import('../pages/ViewerPage').then((module) => ({ default: module.ViewerPage })));

function ViewerRoute() {
  const { t } = useTranslation();
  return <Suspense fallback={<p role="status">{t('app.loading')}</p>}><ViewerPage /></Suspense>;
}

export const routes: RouteObject[] = [{
  element: <AppLayout />,
  children: [
    { path: '/', element: <Navigate to="/yukleme" replace /> },
    { path: '/yukleme', element: <UploadPage /> },
    { path: '/cihazlar', element: <DevicesPage /> },
    { path: '/isler/:jobId?', element: <JobsPage /> },
    { path: '/goruntuleyici/:jobId?', element: <ViewerRoute /> },
    { path: '/hastalar', element: <PatientsPage /> },
    { path: '*', element: <NotFoundPage /> },
  ],
}];

export const router = createHashRouter(routes);
