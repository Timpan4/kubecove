# Pod Exec

Start an interactive process only from the detail page of one namespaced Pod.

Related: [Resource Details](https://github.com/Timpan4/kubecove/wiki/Resource-Details) · [Port Forwarding](https://github.com/Timpan4/kubecove/wiki/Port-Forwarding) · [RBAC and Permissions](https://github.com/Timpan4/kubecove/wiki/RBAC-and-Permissions)

## Prerequisites

- Select the exact Pod in a namespace, then open **Exec** in Resource Details.
- Use Kubernetes access authorized for `pods/exec` in that namespace.
- Treat the session as direct container access. Check the context, namespace, Pod, container, and command before you open a session.

Exec does not start from a Service, Deployment, Job, owner, or selector.

## Open a session

The tab has two ways to start a session:

- **Open /bin/sh in** the default container starts exactly `['/bin/sh']` there.
- **Other** lists `/bin/sh` and `/bin/bash` for each container in the Pod, and **Custom command…**.

The button or menu item you select names the container and command, and selecting it is the confirmation. There is no separate checkbox or start step.

**Custom command…** takes a container and **Arguments, one per line**. Arguments are passed as written, without local shell parsing. For example:

```text
/usr/bin/env
printenv
```

This sends `['/usr/bin/env', 'printenv']`; it does not run through a local shell. Use an explicit shell and arguments when the container requires shell syntax.

## Use the terminal

Each session opens in its own tab in the session dock below the page. The tab names the context, namespace, Pod and container. Start another session from the **Exec** tab of the same Pod or any other Pod in the workspace.

Sessions keep running while you select other resources, close Resource Details or change pages. The **Exec** tab of the Pod shows how many of its sessions are open, and **Show in dock** brings them into view.

The terminal streams process output and sends keyboard input to Kubernetes. Resizing the terminal sends the new dimensions to the session. The toolbar has these controls:

- **Stop session** ends the process and keeps the tab.
- **Restart session** starts the same command in the same container again, only if the same Pod still exists.
- **Clear terminal** clears the displayed output only. It does not alter the process or create a record.
- **Stop and close** on a tab ends its session and removes the tab.

Drag the top edge of the dock to resize it, or focus the edge and use Up, Down, Home and End. **Collapse session dock** leaves only the tabs; sessions keep running. The terminal receives Tab, so press **Ctrl+F6** to move between the terminal and its dock tab. Closing the last tab hides the dock.

When a session ends, the tab shows whether its Pod was **replaced** or is **gone**. KubeCove never reconnects a tab to a replacement Pod. Open the new Pod and start a session there.

Sessions stop when you close their tab, leave the workspace or its context, change the kubeconfig source or remote server, or quit. KubeCove asks before it stops them, except when you quit. Active sessions are also listed under **Pod exec sessions** in the Live Sessions view, where you can stop them.

Output is kept only in the terminal view. There is no transcript, and sessions are not restored after an app restart.

## Verify and recover

- **Shell not found:** select the shell the image provides, or use **Custom command…** with an executable path.
- **Wrong container or command:** stop and close the session, then open a new one with the right container and command.
- **Forbidden:** request the least-privilege `pods/exec` permission for the exact namespace; do not retry until access changes.
- **Connection, command, or exit error:** read the terminal message and session status, then inspect Pod status, events, and logs before starting a new session.
- **Pod could not be checked:** restart does not start until KubeCove can read the Pod again. Check your access and connection, then retry.
- **Scope change:** sessions outside the next workspace or kubeconfig-source scope stop by default. The Live Sessions setting can keep other live sessions running across workspace switches, but sessions open in the dock still stop, after KubeCove asks.
