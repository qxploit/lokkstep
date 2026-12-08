// Sign-in page served at "/". Server component: it reads the httpOnly
// session cookie on the server to decide which panel to show, so no token
// is ever exposed to client JavaScript.
import { cookies } from 'next/headers'
import { SESSION_COOKIE } from '@/lib/cookies'

/** Human readable text for each error code the route handlers can return. */
const ERROR_MESSAGES: Record<string, string> = {
  access_denied: 'Sign-in was cancelled or refused. Please try again.',
  invalid_callback: 'The sign-in response was incomplete. Please start again.',
  invalid_state: 'The sign-in response did not match this browser. Please start again.',
  not_configured: 'Sign-in is not configured on this server yet.',
  token_exchange_failed: 'We could not complete sign-in. Please try again in a moment.',
}

type SignInPageProps = {
  searchParams: Promise<{ error?: string | string[] }>
}

/** Shows the "Continue" button, or the signed-in state with a sign-out button. */
export default async function SignInPage({ searchParams }: SignInPageProps) {
  const cookieStore = await cookies()
  const isSignedIn = cookieStore.has(SESSION_COOKIE)
  const { error } = await searchParams
  const errorCode = Array.isArray(error) ? error[0] : error
  const errorMessage = errorCode
    ? (ERROR_MESSAGES[errorCode] ?? 'Something went wrong. Please try again.')
    : null

  return (
    <main className="flex min-h-dvh items-center justify-center px-6">
      <section className="w-full max-w-sm rounded-2xl bg-panel p-8 shadow-xl">
        <h1 className="text-2xl font-semibold tracking-tight">Lokkstep</h1>

        {errorMessage && (
          <p role="alert" className="mt-4 text-sm text-danger">
            {errorMessage}
          </p>
        )}

        {isSignedIn ? (
          <>
            <p className="mt-2 text-sm text-muted">You are signed in.</p>
            {/* POST form: sign-out must not be triggerable by a plain link. */}
            <form action="/signout" method="post" className="mt-8">
              <button
                type="submit"
                className="w-full rounded-lg border border-muted/40 px-4 py-3 font-medium transition hover:bg-white/5"
              >
                Sign out
              </button>
            </form>
          </>
        ) : (
          <>
            <p className="mt-2 text-sm text-muted">Sign in to continue to your account.</p>
            {/* GET form to the /signin route handler, which redirects to FusionAuth. */}
            <form action="/signin" method="get" className="mt-8">
              <button
                type="submit"
                className="w-full rounded-lg bg-accent px-4 py-3 font-medium text-surface transition hover:brightness-110"
              >
                Continue
              </button>
            </form>
          </>
        )}
      </section>
    </main>
  )
}
