Run tests sparingly: each test command starts the test runner over and uses many CPU cores, and
other reviews share this Mac.
- Run every test file you need in one test command, naming each file, rather than one command per
  file.
- Never run a test command without a file or test-name filter, such as a whole package's or
  folder's tests.
- In `log.md`, name the tests you chose not to run and why.
