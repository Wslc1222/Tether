#import <Foundation/Foundation.h>
#import <arpa/inet.h>
#import <dns_sd.h>

// 每个操作用一条串行队列管理共享 DNS-SD 连接及其子查询。
// Rust 同步取快照，回调不保存 Rust 指针。
@interface PhoneService : NSObject
@property DNSServiceRef resolve;
@property DNSServiceRef lookup;
@property NSString *device;
@property NSString *name;
@property uint16_t port;
@property NSMutableSet<NSString *> *addresses;
@end
@implementation PhoneService
@end

@interface MobileDiscovery : NSObject
@property dispatch_queue_t queue;
@property DNSServiceRef connection;
@property NSMutableDictionary<NSString *, PhoneService *> *phones;
@property BOOL failed;
@end
@implementation MobileDiscovery
@end

static void registered(DNSServiceRef __unused ref, DNSServiceFlags __unused flags, DNSServiceErrorType err,
                       const char * __unused name, const char * __unused type, const char * __unused domain, void *context) {
    ((__bridge MobileDiscovery *)context).failed = err != kDNSServiceErr_NoError;
}

static void address(DNSServiceRef __unused ref, DNSServiceFlags flags, uint32_t index, DNSServiceErrorType err,
                    const char * __unused host, const struct sockaddr *addr, uint32_t __unused ttl, void *context) {
    if (err || !addr) return;
    PhoneService *phone = (__bridge PhoneService *)context;
    char ip[INET6_ADDRSTRLEN];
    NSString *endpoint;
    if (addr->sa_family == AF_INET) {
        if (!inet_ntop(AF_INET, &((const struct sockaddr_in *)addr)->sin_addr, ip, sizeof(ip))) return;
        endpoint = [NSString stringWithFormat:@"%s:%u", ip, phone.port];
    } else if (addr->sa_family == AF_INET6) {
        const struct in6_addr *v6 = &((const struct sockaddr_in6 *)addr)->sin6_addr;
        if (!inet_ntop(AF_INET6, v6, ip, sizeof(ip))) return;
        endpoint = IN6_IS_ADDR_LINKLOCAL(v6)
            ? [NSString stringWithFormat:@"[%s%%%u]:%u", ip, index, phone.port]
            : [NSString stringWithFormat:@"[%s]:%u", ip, phone.port];
    } else return;
    if (flags & kDNSServiceFlagsAdd) [phone.addresses addObject:endpoint];
    else [phone.addresses removeObject:endpoint];
}

static NSString *field(const unsigned char *txt, uint16_t len, const char *key) {
    uint8_t n;
    const void *data = TXTRecordGetValuePtr(len, txt, key, &n);
    return data ? [[NSString alloc] initWithBytes:data length:n encoding:NSUTF8StringEncoding] : nil;
}

static void resolved(DNSServiceRef ref, DNSServiceFlags __unused flags, uint32_t index, DNSServiceErrorType err,
                     const char * __unused full, const char *host, uint16_t port, uint16_t len,
                     const unsigned char *txt, void *context) {
    MobileDiscovery *state = (__bridge MobileDiscovery *)context;
    for (PhoneService *phone in state.phones.allValues) {
        if (phone.resolve != ref) continue;
        if (phone.lookup) DNSServiceRefDeallocate(phone.lookup);
        phone.lookup = NULL;
        [phone.addresses removeAllObjects];
        if (err || !port || ![field(txt, len, "v") isEqual:@"1"]) return;
        phone.device = field(txt, len, "device_id");
        phone.name = field(txt, len, "name");
        if (!phone.device.length || !phone.name.length || [phone.name lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > 64) return;
        phone.port = ntohs(port);
        DNSServiceRef lookup = state.connection;
        if (!DNSServiceGetAddrInfo(&lookup, kDNSServiceFlagsShareConnection, index,
                kDNSServiceProtocol_IPv4 | kDNSServiceProtocol_IPv6, host, address, (__bridge void *)phone))
            phone.lookup = lookup;
        return;
    }
}

static void browsed(DNSServiceRef __unused ref, DNSServiceFlags flags, uint32_t index, DNSServiceErrorType err,
                    const char *name, const char *type, const char *domain, void *context) {
    MobileDiscovery *state = (__bridge MobileDiscovery *)context;
    if (err) { state.failed = YES; return; }
    NSString *key = [NSString stringWithFormat:@"%u:%s", index, name];
    PhoneService *old = state.phones[key];
    if (old.lookup) DNSServiceRefDeallocate(old.lookup);
    if (old.resolve) DNSServiceRefDeallocate(old.resolve);
    [state.phones removeObjectForKey:key];
    if (!(flags & kDNSServiceFlagsAdd)) return;
    DNSServiceRef resolve = state.connection;
    if (DNSServiceResolve(&resolve, kDNSServiceFlagsShareConnection, index, name, type, domain, resolved, context)) return;
    PhoneService *phone = [PhoneService new];
    phone.addresses = [NSMutableSet new];
    phone.resolve = resolve;
    state.phones[key] = phone;
}

void *mobile_start(uint16_t port, const char *host, const char *name, const char *prefix) {
    @autoreleasepool {
        MobileDiscovery *state = [MobileDiscovery new];
        state.queue = dispatch_queue_create("dev.tether.mobile.dns", DISPATCH_QUEUE_SERIAL);
        state.phones = [NSMutableDictionary new];
        DNSServiceRef connection;
        if (DNSServiceCreateConnection(&connection)) return NULL;
        state.connection = connection;
        DNSServiceRef child = connection;
        DNSServiceErrorType err;
        void *context = (__bridge void *)state;
        if (port) {
            TXTRecordRef txt;
            TXTRecordCreate(&txt, 0, NULL);
            err = TXTRecordSetValue(&txt, "v", 1, "1") ||
                  TXTRecordSetValue(&txt, "host_id", strlen(host), host) ||
                  TXTRecordSetValue(&txt, "name", strlen(name), name) ||
                  TXTRecordSetValue(&txt, "fp", 16, prefix) ||
                  DNSServiceRegister(&child, kDNSServiceFlagsShareConnection, 0, host,
                       "_tether-mobile._tcp", "local.", NULL, htons(port), TXTRecordGetLength(&txt),
                       TXTRecordGetBytesPtr(&txt), registered, context);
            TXTRecordDeallocate(&txt);
        } else {
            err = DNSServiceBrowse(&child, kDNSServiceFlagsShareConnection, 0,
                                   "_tether-phone._tcp", "local.", browsed, context);
        }
        if (err || DNSServiceSetDispatchQueue(connection, state.queue)) {
            DNSServiceRefDeallocate(connection);
            return NULL;
        }
        return (__bridge_retained void *)state;
    }
}

typedef void (*PhoneCallback)(void *, const char *, const char *, const char *);
bool mobile_snapshot(void *handle, void *out, PhoneCallback append) {
    MobileDiscovery *state = (__bridge MobileDiscovery *)handle;
    __block BOOL failed;
    dispatch_sync(state.queue, ^{
        @autoreleasepool {
            failed = state.failed;
            for (PhoneService *phone in state.phones.allValues) {
                for (NSString *endpoint in phone.addresses)
                    append(out, phone.device.UTF8String, phone.name.UTF8String, endpoint.UTF8String);
            }
        }
    });
    return !failed;
}

void mobile_stop(void *handle) {
    MobileDiscovery *state = (__bridge_transfer MobileDiscovery *)handle;
    dispatch_sync(state.queue, ^{ DNSServiceRefDeallocate(state.connection); });
}
