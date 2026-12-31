// Narrow ABI glue for Zig cross builds. Keep variadic calls in C on Darwin
// (arm64 passes unnamed arguments on the stack), and handle Winsock's int
// byte counts and pointer-sized SOCKETs without narrowing in Deox.
#include <stdint.h>
#include <stdlib.h>
#ifdef _WIN32
#include <limits.h>
#include <winsock2.h>
#include <windows.h>

static INIT_ONCE once = INIT_ONCE_STATIC_INIT;
static void cleanup(void) { WSACleanup(); }
static BOOL CALLBACK start(PINIT_ONCE init, void *arg, void **context) {
  WSADATA data;
  if (WSAStartup(MAKEWORD(2, 2), &data))
    return FALSE;
  if (atexit(cleanup)) {
    cleanup();
    return FALSE;
  }
  return TRUE;
}
int dx_net_init(void) {
  return InitOnceExecuteOnce(&once, start, NULL, NULL) ? 0 : -1;
}
intptr_t dx_net_socket(int domain, int kind) {
  return WSASocketW(domain, kind, 0, NULL, 0,
                    WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT);
}
intptr_t dx_net_accept(SOCKET fd) {
  SOCKET s = accept(fd, NULL, NULL);
  if (s != INVALID_SOCKET &&
      !SetHandleInformation((HANDLE)s, HANDLE_FLAG_INHERIT, 0)) {
    closesocket(s);
    WSASetLastError(WSAEACCES);
    return -1;
  }
  return s;
}
int dx_net_nonblocking(SOCKET fd, int on) {
  unsigned long v = on;
  return ioctlsocket(fd, FIONBIO, &v);
}
intptr_t dx_net_recv(SOCKET fd, char *p, size_t n, struct sockaddr *addr,
                     int *len) {
  char dummy;
  int count = n > INT_MAX ? INT_MAX : (int)n;
  int rc = recvfrom(fd, n ? p : &dummy, count, 0, addr, len);
  // Winsock reports truncation even after copying the datagram prefix.
  if (rc == SOCKET_ERROR && WSAGetLastError() == WSAEMSGSIZE)
    return count;
  return rc;
}
intptr_t dx_net_send(SOCKET fd, const char *p, size_t n,
                     const struct sockaddr *addr, int len) {
  if (n > INT_MAX) {
    WSASetLastError(WSAEMSGSIZE);
    return -1;
  }
  return sendto(fd, n ? p : "", (int)n, 0, addr, len);
}
intptr_t dx_net_read(SOCKET fd, char *p, size_t n) {
  return dx_net_recv(fd, p, n, NULL, NULL);
}
intptr_t dx_net_write(SOCKET fd, const char *p, size_t n) {
  return dx_net_send(fd, p, n, NULL, 0);
}
#else
#include <errno.h>
#include <fcntl.h>
#include <sys/socket.h>
#include <unistd.h>

static int prepare(int fd) {
  if (fd < 0)
    return fd;
  if (fcntl(fd, F_SETFD, FD_CLOEXEC) == 0)
    return fd;
  int saved = errno;
  close(fd);
  errno = saved;
  return -1;
}
int dx_net_socket(int domain, int kind) {
  return prepare(socket(domain, kind, 0));
}
int dx_net_accept(int fd) { return prepare(accept(fd, NULL, NULL)); }
int dx_net_nonblocking(int fd, int on) {
  int flags = fcntl(fd, F_GETFL);
  if (flags < 0)
    return -1;
  return fcntl(fd, F_SETFL, on ? flags | O_NONBLOCK : flags & ~O_NONBLOCK);
}
#endif
