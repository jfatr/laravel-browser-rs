'use client';

import { signIn } from 'next-auth/react';
import { useRouter } from 'next/navigation';
import { useState } from 'react';

export default function LoginPage() {
  const router = useRouter();
  const [failed, setFailed] = useState(false);

  async function submit(event) {
    event.preventDefault();
    const form = new FormData(event.currentTarget);
    const result = await signIn('credentials', {
      redirect: false,
      email: form.get('email'),
      password: form.get('password'),
    });
    if (result?.ok) {
      router.push('/dashboard');
      router.refresh();
    } else {
      setFailed(true);
    }
  }

  return (
    <form onSubmit={submit}>
      <input id="email" name="email" type="email" />
      <input id="password" name="password" type="password" />
      <button type="submit">Log in</button>
      {failed && <p>Invalid credentials</p>}
    </form>
  );
}
