use super::*;

struct Fixture {
    directory: tempfile::TempDir,
    repository: git2::Repository,
    sha: git2::Oid,
}

impl Fixture {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let directory = tempfile::Builder::new().prefix("ice-pr-").tempdir()?;
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("topic");
        let repository = git2::Repository::init_opts(directory.path(), &options)?;
        let sha = {
            let tree = repository.find_tree(repository.treebuilder(None)?.write()?)?;
            let signature = git2::Signature::now("Ice fixture", "fixture@example.invalid")?;
            repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])?
        };
        Ok(Self {
            directory,
            repository,
            sha,
        })
    }

    fn remote(&self, name: &str, url: &str) -> Result<(), git2::Error> {
        self.repository.remote(name, url)?;
        Ok(())
    }

    fn reference(&self, name: &str) -> Result<(), git2::Error> {
        self.repository
            .reference(name, self.sha, false, "fixture")?;
        Ok(())
    }

    fn config(&self, name: &str, value: &str) -> Result<(), git2::Error> {
        self.repository.config()?.set_str(name, value)?;
        Ok(())
    }

    fn resolve(&self) -> Result<Result<Checkout, Unavailable>, Error> {
        resolve(self.directory.path())
    }
}

#[test]
fn github_remote_identity_uses_the_actual_host_and_both_path_segments() {
    for remote in [
        "https://ignored@GitHub.com/Owner/Repo.git",
        "ssh://git@github.com:22/Owner/Repo.git",
        "git@GitHub.com:Owner/Repo.git",
    ] {
        assert_eq!(
            github_repository(remote),
            Repository::parse("owner/repo"),
            "{remote}"
        );
    }
    for remote in [
        "ssh://git@github.com.evil.test/Owner/Repo.git",
        "https://github.com@other.test/Owner/Repo.git",
        "git@work-alias:Owner/Repo.git",
        "git@github.com:Owner/Repo/Extra.git",
    ] {
        assert_eq!(github_repository(remote), None, "{remote}");
    }
}

#[test]
fn resolves_same_repository_and_reports_detached_and_unpublished()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    fixture.remote("origin", "https://github.com/Ice/Project.git")?;
    assert_eq!(fixture.resolve()?, Err(Unavailable::Unpublished));
    fixture.reference("refs/remotes/origin/topic")?;
    let checkout = fixture.resolve()?.map_err(|error| error.to_string())?;
    assert_eq!(checkout.branch(), "topic");
    assert_eq!(checkout.published_branch(), "ice/project:topic");
    assert_eq!(checkout.target_branch("main"), "ice/project:main");
    fixture.repository.set_head_detached(fixture.sha)?;
    assert_eq!(fixture.resolve()?, Err(Unavailable::Detached));
    Ok(())
}

#[test]
fn resolves_fork_with_an_aliased_tracking_branch_and_explicit_push_remote()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    fixture.remote("origin", "git@github.com:Contributor/Project.git")?;
    fixture.remote("upstream", "https://github.com/Ice/Project.git")?;
    fixture.reference("refs/remotes/origin/sent/topic")?;
    fixture.config("branch.topic.remote", "origin")?;
    fixture.config("branch.topic.merge", "refs/heads/sent/topic")?;
    let checkout = fixture.resolve()?.map_err(|error| error.to_string())?;
    assert_eq!(
        checkout.published_branch(),
        "contributor/project:sent/topic"
    );
    assert_eq!(checkout.target_branch("main"), "ice/project:main");

    fixture.config("branch.topic.remote", "upstream")?;
    fixture.config("branch.topic.merge", "refs/heads/main")?;
    fixture.reference("refs/remotes/upstream/main")?;
    fixture.repository.reference_symbolic(
        "refs/remotes/upstream/HEAD",
        "refs/remotes/upstream/main",
        false,
        "fixture",
    )?;
    assert_eq!(fixture.resolve()?, Err(Unavailable::AmbiguousHead));

    fixture.config("remote.pushDefault", "origin")?;
    fixture.config(
        "remote.origin.push",
        "refs/heads/topic:refs/heads/sent/topic",
    )?;
    assert_eq!(
        fixture.resolve()?.map_err(|error| error.to_string())?,
        checkout
    );
    Ok(())
}

#[test]
fn distinguishes_an_ambiguous_base_from_an_ambiguous_published_branch()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    fixture.remote("origin", "https://github.com/Contributor/Project")?;
    fixture.remote("mirror", "https://github.com/Another/Project")?;
    fixture.reference("refs/remotes/origin/topic")?;
    assert_eq!(fixture.resolve()?, Err(Unavailable::AmbiguousBase));
    fixture.reference("refs/remotes/mirror/topic")?;
    assert_eq!(fixture.resolve()?, Err(Unavailable::AmbiguousHead));
    Ok(())
}

#[tokio::test]
async fn a_checkout_change_invalidates_the_previous_identity_even_at_the_same_commit()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    fixture.remote("origin", "https://github.com/Ice/Project")?;
    fixture.reference("refs/remotes/origin/topic")?;
    fixture.reference("refs/remotes/origin/other")?;
    let checkout = fixture.resolve()?.map_err(|error| error.to_string())?;
    super::super::verify_checkout(fixture.directory.path(), &checkout).await?;
    fixture.reference("refs/heads/other")?;
    fixture.repository.set_head("refs/heads/other")?;
    assert!(matches!(
        super::super::verify_checkout(fixture.directory.path(), &checkout).await,
        Err(Error::CheckoutChanged)
    ));
    Ok(())
}
