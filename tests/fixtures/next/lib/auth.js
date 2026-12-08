import CredentialsProvider from 'next-auth/providers/credentials';
import { laneHeaders } from './backend.js';

export const authOptions = {
  session: { strategy: 'jwt' },
  pages: { signIn: '/login' },
  providers: [
    CredentialsProvider({
      credentials: { email: {}, password: {} },
      async authorize(credentials, request) {
        const response = await fetch(`${process.env.BACKEND_URL}/api/login`, {
          method: 'POST',
          headers: {
            accept: 'application/json',
            'content-type': 'application/json',
            ...laneHeaders(new Headers(request.headers)),
          },
          body: JSON.stringify({ email: credentials.email, password: credentials.password }),
        });
        if (!response.ok) {
          return null;
        }
        const user = await response.json();
        return { id: String(user.id), email: user.email, token: user.token };
      },
    }),
  ],
  callbacks: {
    jwt({ token, user }) {
      if (user) {
        token.backendToken = user.token;
      }
      return token;
    },
    session({ session, token }) {
      session.token = token.backendToken;
      return session;
    },
  },
};
