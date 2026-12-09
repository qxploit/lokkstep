// Live mini visuals for the Workspace, Company and Cloud bento tiles. Each
// one is pure HTML and CSS: the animation timing lives in globals.css and is
// switched off entirely for users who prefer reduced motion, where the
// markup alone still shows a complete, readable scene. The Native AI tile
// streams text and needs state, so it lives in ai-answer-demo.tsx.

// Deploy log lines for the Cloud tile. `at` is the second inside the 12s
// loop when the line appears; the negative animation delay keeps that phase
// on every loop iteration, not just the first.
const deployLogLines = [
  { at: 0.4, text: "$ lokkstep deploy", status: "", tone: "text-text" },
  { at: 1.6, text: "Building the app", status: "done", tone: "text-muted" },
  { at: 2.8, text: "Running checks", status: "passed", tone: "text-muted" },
  { at: 4.0, text: "Uploading the build", status: "done", tone: "text-muted" },
  { at: 5.2, text: "Starting services", status: "healthy", tone: "text-muted" },
  { at: 6.4, text: "Live at app.yourcompany.com", status: "", tone: "text-success" },
];

/** Terminal-style deploy log that types itself line by line in a loop. */
export function DeployLogVisual() {
  return (
    <div
      aria-hidden="true"
      className="overflow-hidden rounded-medium border border-border bg-canvas p-4 font-mono text-caption"
    >
      <div className="mb-3 flex items-center gap-1.5">
        <span className="h-2 w-2 rounded-full bg-neutral-6" />
        <span className="h-2 w-2 rounded-full bg-neutral-6" />
        <span className="h-2 w-2 rounded-full bg-neutral-6" />
      </div>
      <div className="flex min-h-32 flex-col gap-1.5">
        {deployLogLines.map((line) => (
          <p
            key={line.text}
            className={`flex justify-between gap-4 ${line.tone} animate-deploy-line`}
            style={{
              animation: "deploy-log-line 12s linear infinite",
              animationDelay: `${(line.at - 12).toFixed(1)}s`,
            }}
          >
            <span className="truncate">{line.text}</span>
            {line.status ? <span className="text-success">{line.status}</span> : null}
          </p>
        ))}
      </div>
    </div>
  );
}

// Roles and permissions for the Company tile. The matrix is illustrative of
// the access-roles module, which is announced as coming soon at tile level.
const roleColumns = ["Billing", "Payroll", "Deploy", "Docs"];
const roleRows: { role: string; allowed: boolean[] }[] = [
  { role: "Owner", allowed: [true, true, true, true] },
  { role: "Admin", allowed: [false, false, true, true] },
  { role: "Member", allowed: [false, false, true, true] },
  { role: "Guest", allowed: [false, false, false, true] },
];

/** Check mark used for granted permissions. */
function GrantedMark() {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      width={12}
      height={12}
      fill="none"
      stroke="currentColor"
      strokeWidth="2.5"
      strokeLinecap="square"
      className="text-success"
    >
      <path d="M5 13l4 4 10-11" />
    </svg>
  );
}

/** Roles and permissions matrix with a quiet stagger of granted marks. */
export function RolesMatrixVisual() {
  return (
    <div aria-hidden="true" className="overflow-hidden rounded-medium border border-border bg-canvas p-4">
      <div
        className="grid items-center gap-x-2 gap-y-2 text-caption"
        style={{ gridTemplateColumns: "4.25rem repeat(4, minmax(0, 1fr))" }}
      >
        <span />
        {roleColumns.map((column) => (
          // Sans, not mono: four headers must fit the narrow bento tile.
          <span key={column} className="truncate text-center text-muted">
            {column}
          </span>
        ))}
        {roleRows.map((row) => (
          <div key={row.role} className="contents">
            <span className="rounded-small bg-raised px-2 py-1 font-medium text-text">{row.role}</span>
            {row.allowed.map((allowed, columnIndex) => (
              <span key={roleColumns[columnIndex]} className="flex justify-center py-1">
                {allowed ? (
                  <GrantedMark />
                ) : (
                  <span className="text-muted">-</span>
                )}
              </span>
            ))}
          </div>
        ))}
      </div>
    </div>
  );
}

// Cards per column for the Workspace tile. One extra card glides from
// "In progress" to "Done" on a loop (see kanban-card-glide in globals.css).
const kanbanColumns = [
  { name: "Todo", cards: ["Hire a designer", "Plan the launch"] },
  { name: "In progress", cards: ["Draft the launch email"] },
  { name: "Done", cards: ["Send September invoice"] },
];

/** Mini kanban board with a card that moves itself to Done in a loop. */
export function KanbanVisual() {
  return (
    <div aria-hidden="true" className="relative overflow-hidden rounded-medium border border-border bg-canvas p-3">
      <div className="grid min-h-36 grid-cols-3 gap-3">
        {kanbanColumns.map((column) => (
          <div key={column.name} className="rounded-medium bg-surface p-2">
            <p className="px-1 pb-2 font-mono text-caption text-muted">{column.name}</p>
            <div className="flex flex-col gap-2">
              {column.cards.map((card) => (
                <p
                  key={card}
                  className="rounded-small border border-border bg-raised px-2 py-1.5 text-caption text-text"
                >
                  {card}
                </p>
              ))}
            </div>
          </div>
        ))}
      </div>
      {/* The moving card. Its natural position is the Done column, so with
          reduced motion it simply rests there. */}
      <p
        className="animate-kanban-card absolute top-9 w-[26%] rounded-small border border-action bg-raised px-2 py-1.5 text-caption text-text shadow-raised"
        style={{ left: "69%", animation: "kanban-card-glide 8s var(--lk-ease) infinite" }}
      >
        Ship the billing page
      </p>
    </div>
  );
}
