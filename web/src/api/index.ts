import headGlbUrl from '../../fixtures/synthetic-head/head.glb?url';
import { readApiConfig } from './config';
import { createHttpApi } from './http';
import { createMockApi } from './mock';
import type { ApiClient } from './types';

export function createApi(config = readApiConfig()): ApiClient {
  return config.mode === 'real'
    ? createHttpApi({ baseUrl: config.baseUrl, getToken: () => config.token })
    : createMockApi({ loadGlb: () => fetch(headGlbUrl).then((response) => response.arrayBuffer()) });
}
export * from './types';
export { readApiConfig, createHttpApi, createMockApi };
