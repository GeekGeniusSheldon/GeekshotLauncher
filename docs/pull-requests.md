# Pull request builds

Open Versions and add a version to select a Longshot pull request. The launcher fetches the current signed nightly builder, asks it to compile the selected revision with `from-source`, and builds the game locally. Builds from main and pull requests have their own folders.

Type a pull request's number or link, or pick one from the list under it. The launcher looks the number up once you stop typing for a moment, or at once when you press Enter or leave the box. The list then shows that pull request, or says why it can't be built: merged, closed, no such pull request, or open but not listed for building yet.

Review the author, revision and warnings before confirming. Source builds run contributor code with your account’s permissions. For unreviewed code the launcher asks you to confirm the pull request number. A new head commit must be reviewed again.

Export any saves you want to keep separately from the active profile before trying a development build. Use Versions to switch back to an installed release.
