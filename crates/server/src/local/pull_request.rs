use super::Session;
pub use ice_workspace::pull_request::*;

impl Session {
    pub async fn pull_request_candidates(
        &self,
        project_id: &str,
        previous: Option<(&Checkout, u32)>,
    ) -> Result<Lookup, Error> {
        self.project_files(project_id)
            .map_err(|_| Error::Checkout("The project directory is unavailable."))?
            .pull_request_candidates(previous)
            .await
    }

    pub async fn pull_request_summary(
        &self,
        project_id: &str,
        checkout: &Checkout,
        candidate: &Candidate,
    ) -> Result<Summary, Error> {
        self.project_files(project_id)
            .map_err(|_| Error::Checkout("The project directory is unavailable."))?
            .pull_request_summary(checkout, candidate)
            .await
    }

    pub async fn pull_request_comments(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<Comment>, Error> {
        self.project_files(project_id)
            .map_err(|_| Error::Checkout("The project directory is unavailable."))?
            .pull_request_comments(checkout, summary, page)
            .await
    }

    pub async fn pull_request_files(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<File>, Error> {
        self.project_files(project_id)
            .map_err(|_| Error::Checkout("The project directory is unavailable."))?
            .pull_request_files(checkout, summary, page)
            .await
    }

    pub async fn pull_request_patch(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        file: &File,
    ) -> Result<Option<String>, Error> {
        self.project_files(project_id)
            .map_err(|_| Error::Checkout("The project directory is unavailable."))?
            .pull_request_patch(checkout, summary, file)
            .await
    }

    pub async fn pull_request_checks(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<Check>, Error> {
        self.project_files(project_id)
            .map_err(|_| Error::Checkout("The project directory is unavailable."))?
            .pull_request_checks(checkout, summary, page)
            .await
    }

    pub async fn pull_request_statuses(
        &self,
        project_id: &str,
        checkout: &Checkout,
        summary: &Summary,
        page: u32,
    ) -> Result<Page<CommitStatus>, Error> {
        self.project_files(project_id)
            .map_err(|_| Error::Checkout("The project directory is unavailable."))?
            .pull_request_statuses(checkout, summary, page)
            .await
    }
}
