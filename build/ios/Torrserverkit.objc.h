// The functions of TorrServerKit, with the names they have in the library of TorrServer.

#ifndef __Torrserverkit_H__
#define __Torrserverkit_H__

#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

/// Starts the server and returns once it answers at http://127.0.0.1:port. The port is 8090 if 0 is
/// given. Settings, torrents and logs are kept in dataDir.
/// Returns an empty string, or a message if this has failed.
FOUNDATION_EXPORT NSString *TorrserverkitStartServer(long port, NSString *_Nullable dataDir);

/// Stops the server. Returns an empty string, or a message if this has failed.
FOUNDATION_EXPORT NSString *TorrserverkitStopServer(void);

FOUNDATION_EXPORT BOOL TorrserverkitIsRunning(void);

NS_ASSUME_NONNULL_END

#endif
