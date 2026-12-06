---
name: pooled-thread
description: Start a new T3 Code thread for Pensive work in a pooled worktree, which keeps its build from earlier tasks. Use whenever you start a new thread, chat or agent for Pensive in its own worktree, in place of a new T3 worktree.
---

# Pooled thread

A new T3 worktree builds Pensive from scratch and stays on disk until someone deletes it. `script/worktree` keeps a few worktrees, called slots, and hands them out again, so a new thread starts with a warm build. CONTRIBUTING.md explains the pool.

## Starting a thread

1. Run `script/worktree claim <branch>` from the repo root, with a branch name for the task. For work that builds on an unmerged branch, add that branch as the base: `script/worktree claim <branch> <base>`. It prints the slot's path.
2. If every slot is taken, free the ones whose thread is gone. Run `script/worktree list`, and for each claimed slot with an owner, call `t3_thread_read` with the owner as `threadId` and `limit: 1`. If the read fails with `thread_not_found`, or the thread is archived, run `script/worktree release <path>`. `release` refuses a slot with uncommitted changes, so leave those for the user. Then claim again. If no slot frees up, show the user the list and ask which slot to release. Don't fall back to a new T3 worktree.
3. Call `t3_thread_launch` with `workspaceStrategy: {type: "existing_worktree", worktreePath: <path>, branch: <branch>}` and the brief as `message`. If the launch fails, run `script/worktree release <path>`.
4. Run `script/worktree own <path> <threadId>` with the id the launch returned, so a later claim can tell when the thread is gone.
