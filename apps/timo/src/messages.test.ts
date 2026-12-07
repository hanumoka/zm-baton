import { describe, expect, it } from 'vitest';

import { CANCEL, coreNotice, disconnectedText, readMessage } from './messages';

const encoder = new TextEncoder();

describe('readMessage', () => {
  it('reads a refusal as an event of its own', () => {
    const body = encoder.encode(JSON.stringify({ type: 'refused', message: '끝내는 중' }));
    const message = new Uint8Array([1, ...body]);
    expect(readMessage(message)).toEqual({
      kind: 'event',
      event: { type: 'refused', message: '끝내는 중' },
    });
  });
});

describe('disconnectedText', () => {
  it('says only that the connection closed when the core gave no reason', () => {
    expect(disconnectedText(null)).toBe('티모 코어와 연결이 끊겼습니다. 코어가 끝났을 수 있습니다.');
  });

  it('keeps why the core did not attach the window, before the closed connection', () => {
    const why = '이 터미널을 끝내는 중이라 다시 붙지 않았습니다.';
    const text = disconnectedText(why);
    expect(text).toBe(`${why}\n\n그 뒤 티모 코어와 연결이 끊겼습니다. 코어가 끝났을 수 있습니다.`);
  });
});

describe('coreNotice', () => {
  it('starts and ends a line of its own, wherever the cursor was', () => {
    expect(coreNotice('끝내는 중')).toBe(`${CANCEL}\r\n[티모 코어: 끝내는 중]\r\n`);
  });
});
