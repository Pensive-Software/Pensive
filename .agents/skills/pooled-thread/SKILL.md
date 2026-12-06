---
name: pooled-thread
description: Start a new T3 Code thread for Pensive work in a pooled worktree, which keeps its build from earlier tasks, or queue it until one is free. Use whenever you start a new thread, chat or agent for Pensive in its own worktree, in place of a new T3 worktree. Also use to start queued tasks.
---

# Pooled thread

A new T3 worktree builds Pensive from scratch and stays on disk until someone deletes it. `script/worktree` keeps a few worktrees, called slots, and hands them out again, so a new thread starts with a warm build. CONTRIBUTING.md explains the pool. When every slot is taken, tasks wait in a queue and start as slots free up.

## Starting a thread

1. Run `script/worktree claim <branch>` from the repo root, with a branch name for the task. For work that builds on an unmerged branch, add that branch as the base: `script/worktree claim <branch> <base>`. It prints the slot's path.
2. If every slot is taken, free slots as below and claim again. If none frees up, queue the task as below and stop. Don't fall back to a new T3 worktree.
3. Launch the thread into the slot as below.

## Launching into a slot

1. Call `t3_thread_launch` with the task's title, the brief as `message`, and `workspaceStrategy: {type: "existing_worktree", worktreePath: <path>, branch: <branch>}`. If the launch fails, run `script/worktree release <path>`.
2. Run `script/worktree own <path> <threadId>` with the id the launch returned, so a later claim can tell when the thread is gone.

## Freeing slots

Run `script/worktree list`. For each claimed slot with an owner, call `t3_thread_read` with the owner as `threadId` and `limit: 1`. If the read fails with `thread_not_found`, or the thread is archived, run `script/worktree release <path>`. `release` refuses a slot with uncommitted changes, so leave those for the user.

## Queueing a task

1. Pipe the task to `script/worktree queue <branch> [<base>]`: the thread title on the first line, then the brief.
2. Schedule a check. Look for a task titled "Start queued Pensive tasks" in `list_scheduled_tasks`. If it has a `nextRunAt`, a check is already coming, so skip this step. A task that already ran stays listed with `nextRunAt: null`, so pass its `scheduledTaskId` to reuse it. Call `schedule_task` with that title, `schedule: {type: "once", runAt: <15 minutes from now>}`, `bindToCurrentThread: true` and the prompt "Start queued tasks with the pooled-thread skill."
3. Tell the user the task is queued and its place in line.

## Starting queued tasks

Do this when the scheduled check runs, and after you release your own slot.

1. Free slots as above.
2. Run `script/worktree next` until it prints nothing, which means the queue is empty, or fails because every slot is taken. Each time, it prints the slot's path, the branch, the title and then the brief. Launch the thread into the slot as above. If the launch fails, queue the task again.
3. If `script/worktree list` still shows queued tasks, schedule the check again as in Queueing a task.
4. Reply with a link to each thread you started.
