// Home page of the public website. Server component: static markup only,
// no client JavaScript is shipped for it.

/** Renders the landing hero with the product name and a short pitch. */
export default function HomePage() {
  return (
    <main className="mx-auto flex min-h-dvh max-w-3xl flex-col justify-center gap-6 px-6">
      <p className="text-sm uppercase tracking-[0.2em] text-accent">Coming soon</p>
      <h1 className="text-5xl font-semibold tracking-tight sm:text-6xl">Lokkstep</h1>
      <p className="max-w-xl text-lg text-muted">
        One place for your work, in step on desktop, mobile and the web.
      </p>
    </main>
  );
}
