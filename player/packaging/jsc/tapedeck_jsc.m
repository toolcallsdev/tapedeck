#import <Foundation/Foundation.h>
#import <JavaScriptCore/JavaScriptCore.h>
#include <stdio.h>
#include <string.h>

static NSString *const kVersion = @"tapedeck-jsc 1.0.0";
static NSString *const kShim =
    @"if (typeof structuredClone !== 'function') {"
     "  globalThis.structuredClone = function(x) { return x === undefined ? undefined : JSON.parse(JSON.stringify(x)); };"
     "}";

static void write_utf8(FILE *stream, NSString *text) {
    NSData *bytes = [text dataUsingEncoding:NSUTF8StringEncoding];
    if (bytes.length > 0) fwrite(bytes.bytes, 1, bytes.length, stream);
}

static void write_console(FILE *stream, NSArray<JSValue *> *args) {
    for (NSUInteger i = 0; i < args.count; i++) {
        if (i > 0) fputc(' ', stream);
        JSValue *val = args[i];
        NSString *s = val.isUndefined ? @"undefined" : (val.isNull ? @"null" : val.toString);
        write_utf8(stream, s ?: @"");
    }
    fputc('\n', stream);
}

static int fail_msg(NSString *msg, int code) {
    write_utf8(stderr, msg);
    fputc('\n', stderr);
    fflush(stderr);
    return code;
}

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        NSString *scriptPath = nil;
        if (argc == 2 && strcmp(argv[1], "--version") == 0) {
            write_utf8(stdout, kVersion);
            fputc('\n', stdout);
            return fflush(stdout) == 0 ? 0 : 1;
        } else if (argc == 3 && strcmp(argv[1], "--script") == 0) {
            scriptPath = [NSString stringWithUTF8String:argv[2]];
            if (!scriptPath) return fail_msg(@"script path is not valid UTF-8", 1);
        } else if (!(argc == 1 || (argc == 2 && strcmp(argv[1], "-") == 0))) {
            return fail_msg(@"usage: tapedeck-jsc [--version | --script PATH | -]", 2);
        }

        NSError *ioErr = nil;
        NSData *raw = scriptPath
            ? [NSData dataWithContentsOfFile:scriptPath options:0 error:&ioErr]
            : [NSFileHandle.fileHandleWithStandardInput readDataToEndOfFileAndReturnError:&ioErr];
        if (!raw) return fail_msg(ioErr.localizedDescription ?: @"failed to read JavaScript input", 1);

        NSString *source = raw.length == 0 ? @"" : [[NSString alloc] initWithData:raw encoding:NSUTF8StringEncoding];
        if (!source) return fail_msg(@"JavaScript input is not valid UTF-8", 1);

        JSContext *ctx = [[JSContext alloc] init];
        ctx[@"console"] = @{
            @"log": ^(void) { write_console(stdout, JSContext.currentArguments); },
            @"info": ^(void) { write_console(stdout, JSContext.currentArguments); },
            @"warn": ^(void) { write_console(stderr, JSContext.currentArguments); },
            @"error": ^(void) { write_console(stderr, JSContext.currentArguments); },
        };
        [ctx evaluateScript:kShim];
        ctx.exception = nil;
        if (scriptPath) {
            [ctx evaluateScript:source withSourceURL:[NSURL fileURLWithPath:scriptPath]];
        } else {
            [ctx evaluateScript:source];
        }

        JSValue *exc = ctx.exception;
        if (exc) {
            NSString *msg = exc.toString ?: @"JavaScript error";
            JSValue *stack = exc[@"stack"];
            if (stack && !stack.isUndefined && !stack.isNull && stack.toString.length > 0) {
                msg = [NSString stringWithFormat:@"%@\n%@", msg, stack.toString];
            }
            return fail_msg(msg, 1);
        }
        return fflush(stdout) == 0 ? 0 : 1;
    }
}
