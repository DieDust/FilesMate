# Security

Use [GitHub private vulnerability reporting](https://github.com/DieDust/FilesMate/security/advisories/new) for security issues. Include the affected version and the steps needed to confirm the issue with disposable files.

The desktop and preview processes run with the current user's file access. Windows authorization is requested separately when setting up privileged disk indexing. File previews can use installed Windows handlers as well as bundled parsers. Profile data, local indexes, and diagnostic output can contain file paths.
