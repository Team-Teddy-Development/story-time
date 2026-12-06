import { TYPES, appendChangelog, today } from '../domain/story.mjs';
import { assertStoryRepository } from '../ports/story-repository.mjs';

export const STATEMENT_TODO = 'TODO: As a <persona>, I want <goal>, so that <benefit>.';
export const PERSONA_TODO = [
  '- Who: TODO: name who to test as (the product user)',
  '- Sign in as: TODO: role or account, no secrets (or N/A)',
  '- Playbook: TODO: path to an existing playbook, or derive',
  '- Success: TODO: the observable outcome for this persona',
].join('\n');

export async function createStory(repo, input, { prefix = 'ST', date = today() } = {}) {
  assertStoryRepository(repo);
  if (!input?.title?.trim()) throw new Error('A story needs a title.');
  const type = input.type ?? 'story';
  if (!TYPES.includes(type)) throw new Error(`Unknown type "${type}". Use one of: ${TYPES.join(', ')}.`);

  const sections = {};
  if (type === 'spike') {
    sections.Question = input.question ?? 'TODO: the one question this spike answers.';
    sections['Exit Criteria'] = bullets(input.acceptance) || '- [ ] TODO: decision recorded with evidence';
  } else {
    sections.Story = input.statement ?? STATEMENT_TODO;
    sections.Persona = PERSONA_TODO;
    const ac = bullets(input.acceptance);
    if (ac) sections['Acceptance Criteria'] = ac;
  }
  if (input.notes) sections.Notes = input.notes;

  const created = appendChangelog(
    {
      id: await repo.nextId(prefix),
      title: input.title.trim(),
      status: 'draft',
      type,
      epic: input.epic,
      persona: input.persona,
      value: input.value,
      time_criticality: input.time_criticality,
      risk_reduction: input.risk_reduction,
      size: input.size,
      timebox: input.timebox,
      depends_on: input.depends_on ?? [],
      created: date,
      updated: date,
      sections,
    },
    'created',
    date,
  );
  // A size set at creation logs `set size=N`, as story set does, so velocity counts it (ST-206).
  const story = created.size === undefined ? created : appendChangelog(created, `set size=${created.size}`, date);
  const clean = Object.fromEntries(Object.entries(story).filter(([, v]) => v !== undefined));
  await repo.save(clean);
  return clean;
}

function bullets(items = []) {
  return items.map((a) => `- [ ] ${a}`).join('\n');
}
