import type { PrimitiveContext } from "./types";

const ATTACH = Symbol("nsh-ui-sdk.controller.attach");
const DETACH = Symbol("nsh-ui-sdk.controller.detach");
const ATTACHED = Symbol("nsh-ui-sdk.controller.attached");

interface ControllerInternal<Api extends object> {
  [ATTACH]?: (api: Api) => void;
  [DETACH]?: (api: Api) => void;
  [ATTACHED]?: boolean;
}

const isMethodName = (key: PropertyKey) =>
  typeof key === "string" &&
  /^[a-z]/.test(key) &&
  key !== "internal" &&
  key !== "then" &&
  key !== "toJSON";

/**
 * Creates an imperative controller handle outside a component and passes it
 * via the `controller` option. Calls forward to whichever instance is currently
 * attached, safely no-op when detached, and hide `api.internal`.
 */
export function createController<Api extends object>(): Api {
  let current: Api | undefined;
  const methods = new Map<PropertyKey, (...args: unknown[]) => unknown>();

  const read = (key: PropertyKey) =>
    key === "internal"
      ? undefined
      : (current as Record<PropertyKey, unknown> | undefined)?.[key];

  const forward = (key: PropertyKey) => {
    const existing = methods.get(key);
    if (existing) return existing;
    const fn = (...args: unknown[]) => {
      const value = read(key);
      if (typeof value === "function") {
        return value.apply(current, args);
      }
      return undefined;
    };
    methods.set(key, fn);
    return fn;
  };

  const valueOf = (key: PropertyKey) => {
    if (!current) {
      return isMethodName(key) ? forward(key) : undefined;
    }
    const value = read(key);
    return typeof value === "function" ? forward(key) : value;
  };

  const isMember = (key: PropertyKey) =>
    key !== "internal" && !!current && Object.hasOwn(current, key);

  return new Proxy(Object.create(null) as Api, {
    get(_, key) {
      if (key === ATTACH) {
        return (api: Api) => {
          current = api;
        };
      }
      if (key === DETACH) {
        return (api: Api) => {
          if (current === api) current = undefined;
        };
      }
      if (key === ATTACHED) {
        return current !== undefined;
      }
      return valueOf(key);
    },
    has: (_, key) => isMember(key),
    ownKeys: () =>
      current ? Reflect.ownKeys(current).filter(isMember) : [],
    getOwnPropertyDescriptor: (_, key) =>
      isMember(key)
        ? { value: valueOf(key), enumerable: true, configurable: true }
        : undefined,
  });
}

export function attachController<Api extends object>(
  controller: unknown,
  api: Api
) {
  (controller as ControllerInternal<Api> | undefined)?.[ATTACH]?.(api);
}

export function detachController<Api extends object>(
  controller: unknown,
  api: Api
) {
  (controller as ControllerInternal<Api> | undefined)?.[DETACH]?.(api);
}

export function isControllerAttached(controller: unknown): boolean {
  return Boolean(
    (controller as ControllerInternal<any> | undefined)?.[ATTACHED]
  );
}

export function connectController<Api extends object>(
  context: PrimitiveContext<{ controller?: unknown }, any, string>,
  api: Api
) {
  let current = context.options().controller;
  attachController(current, api);

  const stopOptions = context.onOptions((next) => {
    if (next.controller === current) return;
    detachController(current, api);
    current = next.controller;
    attachController(current, api);
  });

  context.onDestroy(() => {
    stopOptions();
    detachController(current, api);
  });
}
