// Throwaway: how long GPUI's shaders take to compile at start, as runtime_shaders does. Never merged.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
int main(int argc, char **argv) {
  @autoreleasepool {
    NSString *src = [NSString stringWithContentsOfFile:@(argv[1]) encoding:NSUTF8StringEncoding error:nil];
    id<MTLDevice> d = MTLCreateSystemDefaultDevice();
    NSError *e = nil;
    NSDate *t = [NSDate date];
    id<MTLLibrary> l = [d newLibraryWithSource:src options:[MTLCompileOptions new] error:&e];
    printf("%s: %s, %lu functions, %.0f ms\n", d.name.UTF8String ?: "no device", l ? "ok" : e.description.UTF8String,
           (unsigned long)l.functionNames.count, -[t timeIntervalSinceNow] * 1000);
  }
}
