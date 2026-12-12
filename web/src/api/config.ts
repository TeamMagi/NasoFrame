interface ApiEnvironment {
  readonly VITE_API_MODE?: string;
  readonly VITE_API_URL?: string;
  readonly VITE_API_TOKEN?: string;
}

export function readApiConfig(env: ApiEnvironment = import.meta.env): {
  mode: 'mock' | 'real'; baseUrl: string; token: string | null;
} {
  let mode: 'mock' | 'real' = 'mock';
  if (env.VITE_API_MODE === 'real') mode = 'real';
  else if (env.VITE_API_MODE !== undefined && env.VITE_API_MODE !== 'mock') {
    console.warn('Geçersiz VITE_API_MODE; mock modu kullanılacak.');
  }
  return {
    mode,
    baseUrl: (env.VITE_API_URL ?? 'http://127.0.0.1:48080').replace(/\/+$/, ''),
    // Yalnız geliştirme: üründe belirteci masaüstü kabuğu verir (SAM-9); üretim derlemesi bu değişkeni reddeder.
    token: env.VITE_API_TOKEN || null,
  };
}
