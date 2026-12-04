# Attach helper

`attach-helper.jar` is embedded into `mocha-core` and executed with the
target JVM's own `java` binary. It is compiled for Java 8 so the same class
works on JDK 8 and newer.

Rebuild it with a JDK 8:

```powershell
javac -cp "$env:JAVA_HOME\lib\tools.jar" -d target\attach-helper-classes `
  crates\mocha-core\java\mocha\attach\AttachHelper.java
jar cf crates\mocha-core\assets\attach-helper.jar `
  -C target\attach-helper-classes .
```
