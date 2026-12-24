use super::*;
use ice::environment::EnvironmentIdentity;
use std::collections::HashSet;

impl BrowserAuth {
    /// A browser may manage another link only if it covers every environment
    /// on that link. Legacy credentials belong to the sharing host alone.
    pub(super) fn managed_ids(
        &self,
        current: &str,
        local: &EnvironmentIdentity,
    ) -> io::Result<HashSet<String>> {
        let allowed = self.environments(current, local)?;
        let allows = |id| allowed.iter().any(|entry| entry.id == id);
        let db = self.lock()?;
        let mut query = db
            .prepare(
                "SELECT c.id, e.choices FROM credentials c
             LEFT JOIN credential_environments e ON c.id = e.id
             WHERE c.expires > unixepoch()",
            )
            .map_err(io::Error::other)?;
        let mut rows = query.query([]).map_err(io::Error::other)?;
        let mut visible = HashSet::new();
        while let Some(row) = rows.next().map_err(io::Error::other)? {
            let choices: Option<String> = row.get(1).map_err(io::Error::other)?;
            let covered = match choices {
                Some(value) => serde_json::from_str::<Vec<EnvironmentIdentity>>(&value)?
                    .iter()
                    .all(|entry| allows(entry.id)),
                None => allows(local.id),
            };
            if covered {
                visible.insert(row.get(0).map_err(io::Error::other)?);
            }
        }
        if !visible.contains(current) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Session expired",
            ));
        }
        Ok(visible)
    }

    // Session management must also recognize remote-only credentials. Local
    // RPC, file and MCP handlers deliberately use the narrower lookup().
    pub(crate) fn browser(&self, request: &HttpRequest) -> actix_web::Result<Option<Client>> {
        let Some(token) = request
            .cookie(&self.cookie_name)
            .and_then(|c| Uuid::parse_str(c.value()).ok())
        else {
            return Ok(None);
        };
        self.lock()
            .map_err(ErrorInternalServerError)?
            .query_row(
                "SELECT id,label,scopes,peer,pending,expires FROM credentials
                WHERE secret=?1 AND pending=0 AND expires>unixepoch()",
                [digest(token)],
                read_client,
            )
            .optional()
            .map_err(ErrorInternalServerError)
    }

    pub(crate) fn environments(
        &self,
        id: &str,
        local: &EnvironmentIdentity,
    ) -> io::Result<Vec<EnvironmentIdentity>> {
        let stored: Option<String> = self
            .lock()?
            .query_row(
                "SELECT choices FROM credential_environments WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(io::Error::other)?;
        match stored {
            Some(value) => Ok(serde_json::from_str(&value)?),
            None => Ok(vec![local.clone()]),
        }
    }

    pub(crate) fn selected(&self, id: &str) -> io::Result<Option<Uuid>> {
        let selected: Option<String> = self
            .lock()?
            .query_row(
                "SELECT selected FROM credential_environments WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(io::Error::other)?
            .flatten();
        selected
            .map(|s| Uuid::parse_str(&s).map_err(io::Error::other))
            .transpose()
    }

    pub(crate) fn active_in(&self, id: &str, environment: Option<Uuid>) -> bool {
        self.lock()
            .and_then(|db| {
                db.query_row(
                    "SELECT EXISTS (
                        SELECT 1 FROM credentials c
                        LEFT JOIN credential_environments e ON e.id = c.id
                        WHERE c.id = ?1 AND e.selected IS ?2
                          AND c.pending = 0 AND c.expires > unixepoch()
                    )",
                    params![id, environment.map(|id| id.to_string())],
                    |row| row.get(0),
                )
                .map_err(io::Error::other)
            })
            .unwrap_or(false)
    }

    // Only called after the gateway has checked membership and opened the destination.
    pub(crate) fn select_environment(
        &self,
        id: &str,
        local: &EnvironmentIdentity,
        environment: Uuid,
    ) -> actix_web::Result<()> {
        let destination = (environment != local.id).then(|| environment.to_string());
        self.lock()
            .map_err(ErrorInternalServerError)?
            .execute(
                "UPDATE credential_environments SET selected=?2 WHERE id=?1",
                params![id, destination],
            )
            .map_err(ErrorInternalServerError)?;
        self.changed();
        Ok(())
    }
}
