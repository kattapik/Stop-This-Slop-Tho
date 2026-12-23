// Node 24+. Replays payment events and reports each merchant's money after every one.
//
// open() returns a new {db, charge} on the case's database. db is a node:sqlite
// DatabaseSync with a table debits(merchant, cents, ...). The database must be
// a file, because each event uses its own connections, as a client retry would.
//
// These money rules belong to this example. Replace them with your team's rules.

// Every inserted, updated or deleted debit row counts as a write, even when the
// amount stays the same. Writes to other tables do not count.
const observers = `
  CREATE TABLE IF NOT EXISTS money_writes(merchant TEXT NOT NULL);
  CREATE TRIGGER IF NOT EXISTS debit_inserted AFTER INSERT ON debits
    BEGIN INSERT INTO money_writes VALUES (NEW.merchant); END;
  CREATE TRIGGER IF NOT EXISTS debit_updated AFTER UPDATE ON debits
    BEGIN INSERT INTO money_writes VALUES (NEW.merchant); END;
  CREATE TRIGGER IF NOT EXISTS debit_deleted AFTER DELETE ON debits
    BEGIN INSERT INTO money_writes VALUES (OLD.merchant); END;
`;

// One statement, so the three numbers come from the same database snapshot.
const state = `
  SELECT COALESCE(SUM(cents), 0) AS balance_cents, COUNT(*) AS debit_count,
    (SELECT COUNT(*) FROM money_writes WHERE merchant = ?1) AS writes
  FROM debits WHERE merchant = ?1
`;

const actions = {
  charge: (outcome) => outcome,
  // The charge commits, then the reply never reaches the caller.
  "charge-lost-reply": () => "timeout",
};

async function connected(open, use) {
  const connection = open();
  try {
    return await use(connection);
  } finally {
    connection.db.close();
  }
}

async function runScenario(open, scenario) {
  await connected(open, ({ db }) => db.exec(observers));
  const observations = [];
  for (const { seq, merchant, request, cents, action } of scenario) {
    if (!Object.hasOwn(actions, action))
      throw Error(`event ${seq}: unknown action ${action}`);
    const outcome = await connected(open, async ({ charge }) =>
      actions[action](await charge(merchant, request, cents)),
    );
    // A new connection sees only what the charge committed.
    const money = await connected(open, ({ db }) => db.prepare(state).get(merchant));
    observations.push({ seq, outcome, ...money });
  }
  return observations;
}

module.exports = { runScenario };
