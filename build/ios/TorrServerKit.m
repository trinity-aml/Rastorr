// Between Objective-C and src/embedded.rs

#import "Torrserverkit.objc.h"

// the server needs them, and an app that links it does not have to know
@import CoreFoundation;
@import Security;

extern char *torrserver_start(int64_t port, const char *_Nullable dir);
extern char *torrserver_stop(void);
extern bool torrserver_is_running(void);
extern void torrserver_free(char *text);

static NSString *message(char *text) {
    if (text == NULL) {
        return @"";
    }
    NSString *message = [NSString stringWithUTF8String:text];
    torrserver_free(text);
    return message ?: @"unknown error";
}

NSString *TorrserverkitStartServer(long port, NSString *dataDir) {
    return message(torrserver_start(port, dataDir.UTF8String));
}

NSString *TorrserverkitStopServer(void) {
    return message(torrserver_stop());
}

BOOL TorrserverkitIsRunning(void) {
    return torrserver_is_running();
}
