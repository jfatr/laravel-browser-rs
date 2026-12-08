import { backend } from '../../../lib/backend.js';

export async function POST(request) {
  const response = await backend('/api/posts', {
    method: 'POST',
    body: JSON.stringify(await request.json()),
  });
  return new Response(null, { status: response.status });
}
