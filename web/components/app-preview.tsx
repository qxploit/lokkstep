// Hero product visual: a realistic mock of the Lokkstep app built entirely
// from HTML and CSS (no image, no heavy library). It shows the workspace
// sidebar, a task list and a chat panel, with the command palette demo
// opening on top. The whole mock is decorative, so it is hidden from
// assistive technology and the headline carries the message.
import { CommandPaletteDemo } from "@/components/command-palette-demo";

// Sidebar navigation of the mock, drawn on the Keystone 24 x 24 icon grid
// (1.5 stroke, square caps, bevel joins). "Tasks" is the active item.
const sidebarItems = [
  { name: "Tasks", icon: "M4 4h16v16H4zM8 12l3 3 5-6", active: true },
  { name: "Chat", icon: "M4 5h16v11H9l-5 4z", active: false },
  { name: "Docs", icon: "M6 3h9l4 4v14H6zM14 3v5h5", active: false },
  { name: "Email", icon: "M3 5h18v14H3zM3 6l9 7 9-7", active: false },
  { name: "Calendar", icon: "M4 5h16v15H4zM4 9h16M8 3v4m8-4v4", active: false },
  { name: "CRM", icon: "M8 10a3 3 0 1 0 0-6 3 3 0 0 0 0 6zm8 0a3 3 0 1 0 0-6M3 20v-3l3-3h4l3 3v3m2-6h3l3 3v3", active: false },
];

// Task rows of the mock. Tags stay generic workspace work so the mock only
// shows what the Workspace pillar does today.
const tasks = [
  { title: "Ship the billing page", tag: "Launch", done: false },
  { title: "Review onboarding flow", tag: "Design", done: false },
  { title: "Send September invoice", tag: "Finance", done: true },
  { title: "Draft the launch email", tag: "Marketing", done: false },
];

// Chat messages of the mock, from teammates with initial avatars.
const chatMessages = [
  { author: "AK", text: "Launch checklist is ready for review." },
  { author: "JM", text: "The billing page is in final review." },
  { author: "AK", text: "Great, shipping it today." },
];

/** Renders one sidebar icon path. */
function SidebarIcon({ d }: { d: string }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      width={16}
      height={16}
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="square"
      strokeLinejoin="bevel"
      className="shrink-0"
    >
      <path d={d} />
    </svg>
  );
}

/** Renders the full app window mock, palette demo included. */
export function AppPreview() {
  return (
    <div
      aria-hidden="true"
      className="relative overflow-hidden rounded-large border border-border bg-surface shadow-overlay"
    >
      {/* Window chrome */}
      <div className="flex items-center gap-2 border-b border-border bg-raised px-4 py-2.5">
        <span className="h-2.5 w-2.5 rounded-full bg-neutral-6" />
        <span className="h-2.5 w-2.5 rounded-full bg-neutral-6" />
        <span className="h-2.5 w-2.5 rounded-full bg-neutral-6" />
        <span className="ml-3 rounded-small bg-surface px-3 py-1 font-mono text-caption text-muted">
          app.lokkstep.com
        </span>
      </div>

      <div className="grid grid-cols-[auto_1fr] sm:grid-cols-[11rem_1fr]">
        {/* Sidebar: icons only on small screens, labelled from sm up */}
        <div className="border-r border-border bg-canvas/60 p-3">
          <ul className="flex flex-col gap-1 text-label">
            {sidebarItems.map((item) => (
              <li
                key={item.name}
                className={`flex items-center gap-2.5 rounded-medium px-2.5 py-1.5 ${
                  item.active ? "bg-raised text-text" : "text-muted"
                }`}
              >
                <SidebarIcon d={item.icon} />
                <span className="hidden sm:inline">{item.name}</span>
              </li>
            ))}
          </ul>
        </div>

        {/* Task list */}
        <div className="p-4 sm:p-5">
          <div className="flex items-baseline justify-between">
            <p className="text-heading font-semibold">Launch week</p>
            <p className="font-mono text-caption text-muted">4 tasks</p>
          </div>
          <ul className="mt-3 flex flex-col gap-2">
            {tasks.map((task) => (
              <li
                key={task.title}
                className="flex items-center gap-3 rounded-medium border border-border bg-canvas/60 px-3 py-2.5"
              >
                <span
                  className={`flex h-4 w-4 shrink-0 items-center justify-center rounded-small border ${
                    task.done ? "border-action bg-action text-on-action" : "border-border"
                  }`}
                >
                  {task.done ? (
                    <svg aria-hidden="true" viewBox="0 0 24 24" width={10} height={10} fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="square">
                      <path d="M5 13l4 4 10-11" />
                    </svg>
                  ) : null}
                </span>
                <span className={`truncate text-label ${task.done ? "text-muted line-through" : "text-text"}`}>
                  {task.title}
                </span>
                <span className="ml-auto hidden shrink-0 rounded-full border border-border px-2 py-0.5 text-caption text-muted sm:inline-block">
                  {task.tag}
                </span>
              </li>
            ))}
          </ul>

          {/* Chat strip */}
          <p className="mt-5 text-label font-medium text-muted">#launch</p>
          <ul className="mt-2 flex flex-col gap-2.5">
            {chatMessages.map((message) => (
              <li key={message.text} className="flex items-start gap-2.5">
                <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-raised font-mono text-caption text-muted">
                  {message.author}
                </span>
                <p className="rounded-medium rounded-tl-none border border-border bg-canvas/60 px-3 py-1.5 text-label text-muted">
                  {message.text}
                </p>
              </li>
            ))}
          </ul>
        </div>
      </div>

      {/* Command palette opening over the workspace */}
      <CommandPaletteDemo />
    </div>
  );
}
