import { getServerSession } from 'next-auth';
import { redirect } from 'next/navigation';
import { authOptions } from '../../lib/auth.js';
import { backend } from '../../lib/backend.js';
import { NewPost } from './new-post.js';

export const dynamic = 'force-dynamic';

export default async function DashboardPage() {
  const session = await getServerSession(authOptions);
  if (!session?.token) {
    redirect('/login');
  }

  const [me, posts] = await Promise.all([
    backend('/api/me').then((response) => response.json()),
    backend('/api/posts').then((response) => response.json()),
  ]);

  return (
    <main>
      <h1>Hello {me.email}</h1>
      <ul>
        {posts.map((title) => (
          <li key={title}>{title}</li>
        ))}
      </ul>
      <NewPost />
    </main>
  );
}
