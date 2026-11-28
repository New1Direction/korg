// Disposable guest transport for demo.py. One EOF-framed Unix socket request
// crosses the private QEMU serial cable as one line of compact JSON.
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <termios.h>
#include <unistd.h>

static int checked(int result, const char *operation) {
    if (result < 0) {
        perror(operation);
        exit(1);
    }
    return result;
}

static void send_all(int fd, const char *bytes, size_t length) {
    while (length > 0) {
        ssize_t n = write(fd, bytes, length);
        if (n <= 0) {
            perror("write");
            exit(1);
        }
        bytes += n;
        length -= n;
    }
}

int main(void) {
    int serial = checked(open("/dev/ttyS1", O_RDWR | O_NOCTTY), "open serial");
    struct termios settings;
    checked(tcgetattr(serial, &settings), "get serial settings");
    cfmakeraw(&settings);
    checked(tcsetattr(serial, TCSANOW, &settings), "set serial settings");

    int listener = checked(socket(AF_UNIX, SOCK_STREAM, 0), "socket");
    struct sockaddr_un addr = {.sun_family = AF_UNIX, .sun_path = "/tmp/witness.sock"};
    checked(bind(listener, (void *)&addr, sizeof(addr)), "bind");
    checked(listen(listener, 4), "listen");
    for (;;) {
        int client = checked(accept(listener, NULL, NULL), "accept");
        char buffer[8192];
        int n;
        while ((n = checked(read(client, buffer, sizeof(buffer)), "read request")) > 0) {
            send_all(serial, buffer, n);
        }
        send_all(serial, "\n", 1);
        char c;
        while (checked(read(serial, &c, 1), "read reply") == 1 && c != '\n') {
            send_all(client, &c, 1);
        }
        close(client);
    }
}
