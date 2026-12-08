'use client';

import { useRouter } from 'next/navigation';

export function NewPost() {
  const router = useRouter();

  async function submit(event) {
    event.preventDefault();
    const form = event.currentTarget;
    await fetch('/api/posts', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ title: new FormData(form).get('title') }),
    });
    form.reset();
    router.refresh();
  }

  return (
    <form onSubmit={submit}>
      <input id="title" name="title" />
      <button type="submit">Publish</button>
    </form>
  );
}
