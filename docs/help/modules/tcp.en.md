# TCP client and server

## Open and use

Choose a client or server. For a client, enter the remote host and port. For a server, enter the local bind address and use port 0 to let the OS allocate a port. Return to an existing session from the connection list; the server tab can open an accepted client terminal.

## Things to know

127.0.0.1 is local only. If listen fails, check the status bar and notification for reasons such as an occupied port. TCP does not preserve write boundaries.

![TCP client and server screen](../images/tcp.jpg)
