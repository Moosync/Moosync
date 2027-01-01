#import <Security/Security.h>

#import "common.h"

static NSMutableDictionary *secretQuery(void) {
    return [@{
        (__bridge id)kSecClass : (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService : @"moosync",
        (__bridge id)kSecAttrAccount : @"preferences",
    } mutableCopy];
}

int32_t moosync_ios_keychain_set(const uint8_t *bytes, size_t length) {
    NSData *data = [NSData dataWithBytes:bytes length:length];
    NSDictionary *update = @{(__bridge id)kSecValueData : data};
    OSStatus status =
        SecItemUpdate((__bridge CFDictionaryRef)secretQuery(), (__bridge CFDictionaryRef)update);
    if (status != errSecItemNotFound) {
        return status;
    }
    NSMutableDictionary *item = secretQuery();
    item[(__bridge id)kSecValueData] = data;
    // Playback continues on the lock screen, where the secret has to stay readable.
    item[(__bridge id)kSecAttrAccessible] =
        (__bridge id)kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly;
    return SecItemAdd((__bridge CFDictionaryRef)item, NULL);
}

/// Copies the secret into `buffer` and stores its size in `length`.
int32_t moosync_ios_keychain_get(uint8_t *buffer, size_t capacity, size_t *length) {
    NSMutableDictionary *query = secretQuery();
    query[(__bridge id)kSecReturnData] = @YES;
    query[(__bridge id)kSecMatchLimit] = (__bridge id)kSecMatchLimitOne;
    CFTypeRef result = NULL;
    OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
    if (status != errSecSuccess) {
        return status;
    }
    NSData *data = CFBridgingRelease(result);
    if (data.length > capacity) {
        return errSecBufferTooSmall;
    }
    [data getBytes:buffer length:data.length];
    *length = data.length;
    return errSecSuccess;
}
