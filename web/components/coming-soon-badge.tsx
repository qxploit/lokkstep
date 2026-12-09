// Badge marking announced features that have not shipped yet, so marketing
// copy stays honest about what exists today.
/** Renders a small "Coming soon" pill next to a feature or plan name. */
export function ComingSoonBadge() {
  return (
    <span className="ml-2 inline-block rounded-full border border-border bg-surface px-2 py-0.5 align-middle text-caption font-medium text-muted">
      Coming soon
    </span>
  );
}
