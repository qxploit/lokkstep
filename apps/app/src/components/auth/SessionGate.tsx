// SessionGate: renders the app only for a signed-in user.
//
// On load it asks the gateway who is signed in (TanStack Query). While that
// runs it shows a loading screen; when no session exists it sends the
// browser to the authentication front, which returns here after sign-in.
// Pages read the user with useSignedInUser().
import { useQuery } from '@tanstack/solid-query'
import {
  type Accessor,
  createContext,
  createEffect,
  Match,
  type ParentProps,
  Switch,
  useContext,
} from 'solid-js'
import { buildSignInUrl } from '../../lib/auth-config'
import { fetchSignedInUser, type SignedInUser, SignInRequiredError } from '../../lib/session'
import { Button } from '../ui/Button'

/** Query key of the current user; invalidate it to re-check the session. */
export const SIGNED_IN_USER_QUERY_KEY = ['session', 'me'] as const

const SignedInUserContext = createContext<Accessor<SignedInUser>>()

/** The signed-in user. Only usable below <SessionGate>. */
export function useSignedInUser(): Accessor<SignedInUser> {
  const user = useContext(SignedInUserContext)
  if (!user) throw new Error('useSignedInUser() must be used inside <SessionGate>')
  return user
}

/** Full-screen message used for the loading and error states. */
function CenteredMessage(props: ParentProps) {
  return (
    <div class="flex min-h-screen flex-col items-center justify-center gap-4 bg-neutral-950 text-sm text-neutral-400">
      {props.children}
    </div>
  )
}

export function SessionGate(props: ParentProps) {
  const session = useQuery(() => ({
    queryKey: SIGNED_IN_USER_QUERY_KEY,
    queryFn: fetchSignedInUser,
    // fetchSignedInUser already retries once through /refresh; a second
    // round would only delay the redirect to sign-in.
    retry: false,
    // Re-check when the user comes back to the tab, so an ended session is
    // noticed without a reload.
    refetchOnWindowFocus: true,
  }))

  const needsSignIn = () => session.error instanceof SignInRequiredError

  // Leave the app for the sign-in page; it brings the user back to this
  // exact URL (the auth front checks it against its allowlist).
  createEffect(() => {
    if (needsSignIn()) window.location.assign(buildSignInUrl(window.location.href))
  })

  return (
    <Switch>
      <Match when={session.data}>
        {(user) => (
          <SignedInUserContext.Provider value={user}>{props.children}</SignedInUserContext.Provider>
        )}
      </Match>
      <Match when={needsSignIn()}>
        <CenteredMessage>
          <p>Redirecting to sign-in...</p>
        </CenteredMessage>
      </Match>
      <Match when={session.isError}>
        <CenteredMessage>
          <p class="text-red-400">Could not check your session. Is the gateway running?</p>
          <Button variant="secondary" onClick={() => session.refetch()}>
            Try again
          </Button>
        </CenteredMessage>
      </Match>
      <Match when={session.isPending}>
        <CenteredMessage>
          <p role="status">Checking your session...</p>
        </CenteredMessage>
      </Match>
    </Switch>
  )
}
