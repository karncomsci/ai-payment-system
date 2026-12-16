function isTestDatabase(value) {
  try {
    const database = new URL(value);
    return (
      ["postgres:", "postgresql:"].includes(database.protocol) &&
      database.hostname === "test-db" &&
      database.port === "5432" &&
      database.username === "commerce_test" &&
      database.pathname === "/commerce_test" &&
      !database.search &&
      !database.hash
    );
  } catch {
    return false;
  }
}

if (!isTestDatabase(process.env.TEST_DATABASE_URL)) {
  console.error("TEST_DATABASE_URL must target commerce_test on the isolated test-db service.");
  process.exitCode = 1;
}
