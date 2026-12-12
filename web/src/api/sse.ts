export interface SseMessage {
  id: string | null;
  event: string;
  data: string;
}

export interface SseParser {
  readonly retryMs: number | null;
  push(chunk: string): void;
  end(): void;
}

export function createSseParser(onMessage: (message: SseMessage) => void): SseParser {
  let line = '';
  let skipLf = false;
  let atStart = true;
  let ended = false;
  let id: string | null = null;
  let event = '';
  let data: string[] = [];
  let retryMs: number | null = null;

  function acceptLine() {
    const current = line;
    line = '';
    if (current === '') {
      const message = { id, event: event || 'message', data: data.join('\n') };
      event = '';
      data = [];
      if (message.data !== '') onMessage(message);
      return;
    }
    if (current.startsWith(':')) return;
    const colon = current.indexOf(':');
    const field = colon < 0 ? current : current.slice(0, colon);
    let value = colon < 0 ? '' : current.slice(colon + 1);
    if (value.startsWith(' ')) value = value.slice(1);
    switch (field) {
      case 'data': data.push(value); break;
      case 'event': event = value; break;
      case 'id': if (!value.includes('\0')) id = value; break;
      case 'retry':
        if (/^[0-9]+$/.test(value) && Number.isFinite(Number(value))) retryMs = Number(value);
        break;
    }
  }

  return {
    get retryMs() { return retryMs; },
    push(chunk) {
      if (ended) return;
      for (const character of chunk) {
        if (atStart) {
          atStart = false;
          if (character === '\uFEFF') continue;
        }
        if (skipLf) {
          skipLf = false;
          if (character === '\n') continue;
        }
        if (character === '\r' || character === '\n') {
          skipLf = character === '\r';
          acceptLine();
        } else {
          line += character;
        }
      }
    },
    end() {
      ended = true;
      line = '';
      data = [];
      event = '';
    },
  };
}
