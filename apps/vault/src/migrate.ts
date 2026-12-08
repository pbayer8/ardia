import { createPool, migrate } from "./db.ts";

const pool = createPool(process.env.DATABASE_URL || undefined, 1);
try {
  const applied = await migrate(pool);
  console.log(applied.length ? `applied ${applied.join(", ")}` : "the database is up to date");
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
} finally {
  await pool.end();
}
