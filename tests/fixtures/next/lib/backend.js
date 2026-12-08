import { getServerSession } from 'next-auth';
import { headers } from 'next/headers';
import { authOptions } from './auth.js';

export const LANE_HEADER = 'x-laravel-lane';

export function laneHeaders(source) {
  const forwarded = { 'x-forwarded-host': source.get('host') ?? '' };
  const lane = source.get(LANE_HEADER);
  if (lane) {
    forwarded[LANE_HEADER] = lane;
  }
  return forwarded;
}

export async function backend(path, init = {}) {
  const session = await getServerSession(authOptions);
  const incoming = await headers();
  return fetch(`${process.env.BACKEND_URL}${path}`, {
    ...init,
    cache: 'no-store',
    headers: {
      accept: 'application/json',
      'content-type': 'application/json',
      ...laneHeaders(incoming),
      ...(session?.token ? { authorization: `Bearer ${session.token}` } : {}),
      ...init.headers,
    },
  });
}
