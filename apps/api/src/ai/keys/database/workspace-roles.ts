// Workspace roles as seen by the key vault, and the permissions on
// workspace-level AI keys.
//
// Memberships are owned by the Rust core (services/api, table
// public.workspace_members, roles owner | admin | member). The gateway only
// READS them, in the same database, to decide who may add or use a shared
// key. The mapping from roles to permissions lives in one place below; the
// RBAC module (docs/specs/01-rbac-positions.md) will replace it with real
// permission checks without changing the callers.
import { sql } from 'drizzle-orm'
import type { PostgresJsDatabase } from 'drizzle-orm/postgres-js'

export type WorkspaceRole = 'owner' | 'admin' | 'member'

/** Permissions on workspace AI keys, named `resource:action` like the core. */
export type AiKeyPermission =
  /** Chat through one of the workspace's keys. */
  | 'ai_keys:use'
  /** Add, list and revoke the workspace's keys. */
  | 'ai_keys:manage'

/** Built-in roles that hold each permission (owner and admin for now). */
export const AI_KEY_PERMISSION_ROLES: Readonly<Record<AiKeyPermission, readonly WorkspaceRole[]>> =
  {
    'ai_keys:use': ['owner', 'admin'],
    'ai_keys:manage': ['owner', 'admin'],
  }

export function roleHasPermission(
  role: WorkspaceRole | null,
  permission: AiKeyPermission,
): boolean {
  return role !== null && AI_KEY_PERMISSION_ROLES[permission].includes(role)
}

export interface WorkspaceRoleReader {
  /** The user's role in the workspace, or null when not a member. */
  roleOf(userId: string, workspaceId: string): Promise<WorkspaceRole | null>
}

/** Reads public.workspace_members, the table the Rust core writes. */
export class PostgresWorkspaceRoleReader implements WorkspaceRoleReader {
  constructor(private readonly database: PostgresJsDatabase<Record<string, unknown>>) {}

  async roleOf(userId: string, workspaceId: string): Promise<WorkspaceRole | null> {
    const rows = await this.database.execute<{ role: WorkspaceRole }>(
      sql`select role::text as role from public.workspace_members where workspace_id = ${workspaceId}::uuid and user_id = ${userId} limit 1`,
    )
    return rows[0]?.role ?? null
  }
}
