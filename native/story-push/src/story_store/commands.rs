//! Application commands over the repository. They are the only callers that build drafts from
//! user input; each is one repository transaction, so no compensation is needed here.

use super::{
    domain::{Expected, Link, Story, StoryDraft, StoryError},
    ports::StoryRepository,
};

pub struct StoryCommands<'a> {
    repo: &'a mut dyn StoryRepository,
}

impl<'a> StoryCommands<'a> {
    pub fn new(repo: &'a mut dyn StoryRepository) -> Self {
        Self { repo }
    }

    /// `story new`: the id comes from the store, and the story starts as a draft.
    pub fn create(
        &mut self,
        prefix: &str,
        repository: &str,
        title: &str,
        statement: &str,
        links: Vec<Link>,
    ) -> Result<Story, StoryError> {
        if title.trim().is_empty() {
            return Err(StoryError::Invalid("title is empty".into()));
        }
        let id = self.repo.next_id(prefix)?;
        self.repo.save(
            StoryDraft {
                markdown: format!("# {title}\n\n## Story\n{statement}\n"),
                id,
                repository: repository.into(),
                title: title.into(),
                status: "draft".into(),
                links,
            },
            Expected::Absent,
        )
    }

    /// `story set ID status=...` and `story_accept`: the caller's sha256 must be current.
    pub fn set_status(
        &mut self,
        id: &str,
        status: &str,
        expected_sha256: &str,
    ) -> Result<Story, StoryError> {
        let current = self
            .repo
            .get(id)?
            .ok_or_else(|| StoryError::NotFound(id.into()))?;
        let draft = StoryDraft {
            status: status.into(),
            ..current.draft()
        };
        self.repo
            .save(draft, Expected::Sha256(expected_sha256.into()))
    }
}
