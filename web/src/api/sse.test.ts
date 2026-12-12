// @vitest-environment node
import { describe, expect, it } from 'vitest';
import { createSseParser } from './sse';
import type { SseMessage } from './sse';

function parse(chunks: string[], finish = true) {
  const messages: SseMessage[] = [];
  const parser = createSseParser((message) => messages.push(message));
  chunks.forEach((chunk) => parser.push(chunk));
  if (finish) parser.end();
  return { messages, parser };
}

describe('Artımlı SSE ayrıştırıcısı', () => {
  const input = '\uFEFF: canlı\r\nid: 7\r\nevent: ilerleme\r\ndata: ilk\r\ndata: ikinci\r\n\r\ndata: son\n\n';

  it.each([
    ['tek parça', [input]],
    ['karakter karakter', [...input]],
    ['CR ve LF farklı parçalar', input.split(/(?=\n)/)],
  ] satisfies [string, string[]][])('%s girişi aynı sırayla ayrıştırır', (_name, chunks) => {
    expect(parse(chunks).messages).toEqual([
      { id: '7', event: 'ilerleme', data: 'ilk\nikinci' },
      { id: '7', event: 'message', data: 'son' },
    ]);
  });

  it('LF, CR ve CRLF sonlarını, bölünmüş CRLF dahil işler', () => {
    expect(parse(['data: a\r', '\n\r', '\ndata: b\r\rdata: c\n\n']).messages.map((message) => message.data))
      .toEqual(['a', 'b', 'c']);
  });

  it('yorumları ve bilinmeyen alanları atlar; yalnız tek boşluğu kaldırır', () => {
    expect(parse([': yorum\nunknown: atla\ndata:  iki\ndata:son\ndata:\n\n']).messages)
      .toEqual([{ id: null, event: 'message', data: ' iki\nson\n' }]);
  });

  it('id değerini korur, NUL içereni atlar ve boş id ile sıfırlar', () => {
    expect(parse(['id: ilk\ndata: a\n\nid: bo\0zuk\ndata: b\n\nid\ndata: c\n\n']).messages)
      .toEqual([
        { id: 'ilk', event: 'message', data: 'a' },
        { id: 'ilk', event: 'message', data: 'b' },
        { id: '', event: 'message', data: 'c' },
      ]);
  });

  it('retry değerini yalnız rakamlardan oluşuyorsa kaydeder', () => {
    const { parser } = parse([], false);
    expect(parser.retryMs).toBeNull();
    parser.push('retry: 0012\n');
    expect(parser.retryMs).toBe(12);
    for (const value of ['-1', '+1', '1.5', '1e2', ' 2', '', 'Infinity']) {
      parser.push(`retry: ${value}\n`);
      expect(parser.retryMs).toBe(12);
    }
    parser.push('retry: 0\n');
    expect(parser.retryMs).toBe(0);
    parser.push('retry: 99999999999\n');
    expect(parser.retryMs).toBe(99_999_999_999);
  });

  it('boş data ve yalnız alanlardan oluşan bloklar olay üretmez', () => {
    expect(parse(['\n: canlı\n\nevent: özel\nid: 1\n\ndata:\n\ndata\n\ndata: var\n\n']).messages)
      .toEqual([{ id: '1', event: 'message', data: 'var' }]);
  });

  it('BOM yalnız baştaysa kaldırılır; boş ilk parça başlangıcı tüketmez', () => {
    expect(parse(['', '\uFEFFdata: a\uFEFF\n\n\uFEFFdata: atlanır\n\n']).messages)
      .toEqual([{ id: null, event: 'message', data: 'a\uFEFF' }]);
  });

  it.each(['data: yarım', 'data: yarım\n', 'data: yarım\r', 'id: 1\ndata: yarım\nevent: özel\n'])
    ('end tamamlanmamış olayı göndermez: %j', (unfinished) => {
      const { parser, messages } = parse([unfinished]);
      parser.end();
      expect(messages).toEqual([]);
    });
});
