import { createContext, useContext, useState, type ReactNode } from 'react';
import { createApi, type ApiClient } from './index';

const defaultClient = createApi();
const ApiContext = createContext<ApiClient>(defaultClient);

export function ApiProvider({ client, children }: { client?: ApiClient; children: ReactNode }) {
  const [instance] = useState(() => client ?? defaultClient);
  return <ApiContext.Provider value={instance}>{children}</ApiContext.Provider>;
}

export function useApi(): ApiClient { return useContext(ApiContext); }
