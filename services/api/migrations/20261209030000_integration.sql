-- Integration of the access (RBAC), tasks and chat modules.
--
-- The tasks and chat migrations were written before the `groups` table
-- existed, so `projects.team_id` and `channels.team_id` had no foreign key.
-- Teams are `groups` rows (kind 'team', checked by the services); both
-- columns now reference them within the same workspace.
--
-- Teams are soft-deleted (`groups.deleted_at`) and a team that still owns
-- live projects or channels cannot be deleted (the modules register a team
-- content check with the access engine). A hard delete only happens with
-- the whole workspace; should a group row disappear otherwise, its content
-- stays and simply leaves the team (`SET NULL (team_id)` keeps the
-- workspace column, which is part of the composite key).

ALTER TABLE projects
    ADD CONSTRAINT projects_team_fkey
    FOREIGN KEY (workspace_id, team_id) REFERENCES groups (workspace_id, id)
    ON DELETE SET NULL (team_id);

ALTER TABLE channels
    ADD CONSTRAINT channels_team_fkey
    FOREIGN KEY (workspace_id, team_id) REFERENCES groups (workspace_id, id)
    ON DELETE SET NULL (team_id);
