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
    <main className="relative isolate flex min-h-dvh flex-col items-center justify-center px-4 py-12 sm:px-6">
      {/* Warm amber light pooled behind the card, echoing the brand rule that
          amber concentrates at contact points. Decorative. */}
      <div aria-hidden="true" className="auth-glow absolute inset-0 -z-10" />

      <section
        aria-labelledby="signin-heading"
        className="w-full max-w-sm rounded-extra-large border border-border bg-raised p-8 shadow-overlay sm:p-10"
      >
        {/* Keystone lockup, swapped between the dark- and light-field artwork
            with the same system preference as the design tokens. */}
        <picture>
          <source media="(prefers-color-scheme: light)" srcSet="/logo-light.svg" />
          <img src="/logo-dark.svg" alt="Lokkstep" width={143} height={28} />
        </picture>

        <h1 id="signin-heading" className="mt-8 text-title font-semibold tracking-tight">
          {isSignedIn ? 'Welcome back' : 'Sign in'}
        </h1>

        {errorMessage && (
          <div
            role="alert"
            className="mt-5 flex items-start gap-3 rounded-medium border border-danger/60 bg-danger/10 px-4 py-3 text-label text-danger"
          >
            <svg
              aria-hidden="true"
              viewBox="0 0 24 24"
              width={18}
              height={18}
              fill="none"
              stroke="currentColor"
              strokeWidth="1.5"
              strokeLinecap="square"
              strokeLinejoin="bevel"
              className="mt-px shrink-0"
            >
              <path d="M12 3 2 20h20zM12 10v4m0 3v.5" />
            </svg>
            <p>{errorMessage}</p>
          </div>
        )}

        {isSignedIn ? (
          <>
            <p className="mt-2 flex items-center gap-2 text-label text-muted">
              <span aria-hidden="true" className="h-2 w-2 rounded-full bg-success" />
              You are signed in.
            </p>
            {/* POST form: sign-out must not be triggerable by a plain link. */}
            <form action="/signout" method="post" className="mt-8">
              <button
                type="submit"
                className="w-full rounded-medium border border-border bg-surface px-4 py-3 font-medium transition-colors duration-90 hover:border-action"
              >
                Sign out
              </button>
            </form>
          </>
        ) : (
          <>
            <p className="mt-2 text-label text-muted">Continue to your Lokkstep account.</p>
            {/* GET form to the /signin route handler, which redirects to the identity provider. */}
            <form action="/signin" method="get" className="mt-8">
              <button
                type="submit"
                className="group flex w-full items-center justify-center gap-2 rounded-medium bg-action px-4 py-3 font-medium text-on-action shadow-raised transition-opacity duration-90 hover:opacity-90"
              >
                Continue
                <svg
                  aria-hidden="true"
                  viewBox="0 0 24 24"
                  width={18}
                  height={18}
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.5"
                  strokeLinecap="square"
                  strokeLinejoin="bevel"
                  className="transition-transform duration-90 group-hover:translate-x-0.5"
                >
                  <path d="M5 12h14m-6-6 6 6-6 6" />
                </svg>
              </button>
            </form>
          </>
        )}

        <p className="mt-8 flex items-center gap-2 border-t border-border pt-6 text-caption text-muted">
          <svg
            aria-hidden="true"
            viewBox="0 0 24 24"
            width={14}
            height={14}
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="square"
            strokeLinejoin="bevel"
            className="shrink-0"
          >
            <path d="M6 10h12v11H6zM9 10V7a3 3 0 0 1 6 0v3" />
          </svg>
          Secure sign-in with OAuth 2.0 and PKCE.
        </p>
      </section>
    </main>
  )
}
