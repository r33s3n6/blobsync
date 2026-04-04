import { useEffect, useRef } from 'react';

/**
 * WS 事件类型，与 Rust 服务端 WsEvent 完全对应。
 * serde 序列化格式：{ type: "...", data: {...} } 或仅 { type: "..." }（无字段变体）
 */
export type WsEvent =
    | { type: 'NodesChanged'; data: { node_ids: string[] } }
    | { type: 'SyncCompleted' }
    | { type: 'BlobCached'; data: { blob_id: string; tier: string } }
    | { type: 'PinProgress'; data: { pending: number; active: boolean } };

export interface WsHandlers {
    onEvent: (event: WsEvent) => void;
    onConnect?: () => void;
    onDisconnect?: () => void;
}

/**
 * 自动重连的 WebSocket hook。
 * - 断线后指数退避重连（1s → 30s）
 * - handlers 引用稳定，不需要在 deps 中声明
 * - 适用于浏览器和 WKWebView（iOS Tauri），url 可由调用方定制
 */
export function useWebSocket(url: string, handlers: WsHandlers): void {
    // 用 ref 存 handlers，避免 effect 重跑
    const handlersRef = useRef(handlers);
    handlersRef.current = handlers;

    useEffect(() => {
        let ws: WebSocket | null = null;
        let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
        let retryDelay = 1_000;
        let unmounted = false;

        function connect() {
            if (unmounted) return;
            ws = new WebSocket(url);

            ws.onopen = () => {
                retryDelay = 1_000;
                handlersRef.current.onConnect?.();
            };

            ws.onmessage = (e: MessageEvent) => {
                try {
                    const event = JSON.parse(e.data as string) as WsEvent;
                    handlersRef.current.onEvent(event);
                } catch {
                    // 忽略无法解析的消息
                }
            };

            ws.onclose = () => {
                handlersRef.current.onDisconnect?.();
                if (!unmounted) {
                    reconnectTimer = setTimeout(connect, retryDelay);
                    retryDelay = Math.min(retryDelay * 2, 30_000);
                }
            };

            ws.onerror = () => {
                ws?.close();
            };
        }

        connect();

        return () => {
            unmounted = true;
            clearTimeout(reconnectTimer);
            ws?.close();
        };
    }, [url]);
}

/** 根据当前页面协议构造 WS URL（兼容 http/https）*/
export function buildWsUrl(path: string): string {
    const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    return `${proto}//${window.location.host}${path}`;
}
