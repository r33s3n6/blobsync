import { useEffect, useState } from 'react';
import { api } from '../api';
import type { ClientNode, NodeId } from '../types';

interface BrowserStep {
    id: NodeId | null;
    name: string;
}

const ROOT_STEP: BrowserStep = { id: null, name: '根目录' };

interface MoveNodeSectionProps {
    node: ClientNode;
    onUpdated: (node: ClientNode) => void;
    onStructureChanged: () => void;
}

export function MoveNodeSection({
    node,
    onUpdated,
    onStructureChanged,
}: MoveNodeSectionProps) {
    const [open, setOpen] = useState(false);
    const [browserPath, setBrowserPath] = useState<BrowserStep[]>([ROOT_STEP]);
    const [folders, setFolders] = useState<ClientNode[]>([]);
    const [loading, setLoading] = useState(false);
    const [movingKey, setMovingKey] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);

    const currentTarget = browserPath[browserPath.length - 1];

    useEffect(() => {
        setOpen(false);
        setBrowserPath([ROOT_STEP]);
        setFolders([]);
        setLoading(false);
        setMovingKey(null);
        setError(null);
    }, [node.id]);

    useEffect(() => {
        if (!open) {
            return;
        }

        let cancelled = false;
        const loadFolders = async () => {
            setLoading(true);
            setError(null);
            try {
                const results = currentTarget.id
                    ? await api.listChildren(currentTarget.id)
                    : await api.listRoots();
                if (cancelled) {
                    return;
                }
                setFolders(
                    results.filter(
                        (candidate) =>
                            candidate.node_type === 'Folder' && candidate.id !== node.id,
                    ),
                );
            } catch (e: unknown) {
                if (cancelled) {
                    return;
                }
                const message = e instanceof Error ? e.message : String(e);
                setError(message);
            } finally {
                if (!cancelled) {
                    setLoading(false);
                }
            }
        };

        void loadFolders();
        return () => {
            cancelled = true;
        };
    }, [currentTarget.id, node.id, open]);

    const closePicker = () => {
        setOpen(false);
        setBrowserPath([ROOT_STEP]);
        setFolders([]);
        setLoading(false);
        setMovingKey(null);
        setError(null);
    };

    const browseInto = (folder: ClientNode) => {
        setBrowserPath((prev) => [...prev, { id: folder.id, name: folder.name }]);
        setError(null);
    };

    const browseToStep = (index: number) => {
        setBrowserPath((prev) => prev.slice(0, index + 1));
        setError(null);
    };

    const moveTo = async (newParentId: NodeId | null, targetLabel: string) => {
        if (movingKey) {
            return;
        }
        if (newParentId === node.parent_id) {
            closePicker();
            return;
        }

        const targetKey = newParentId ?? '__root__';
        setMovingKey(targetKey);
        setError(null);
        try {
            await api.moveNode(node.id, newParentId);
            const updated = await api.getNode(node.id);
            onUpdated(updated);
            onStructureChanged();
            closePicker();
        } catch (e: unknown) {
            const message = e instanceof Error ? e.message : String(e);
            setError(`移动到 ${targetLabel} 失败：${message}`);
        } finally {
            setMovingKey(null);
        }
    };

    return (
        <div className="rounded-lg border border-gray-800 bg-gray-950/40 p-3">
            <div className="flex items-center justify-between gap-3">
                <div>
                    <p className="text-xs text-gray-500">位置</p>
                    <p className="text-sm text-gray-200">{node.parent_id ? '子文件夹' : '根目录'}</p>
                </div>
                <button
                    onClick={() => {
                        if (open) {
                            closePicker();
                            return;
                        }
                        setBrowserPath([ROOT_STEP]);
                        setFolders([]);
                        setError(null);
                        setOpen(true);
                    }}
                    className="rounded-md border border-gray-700 px-2.5 py-1 text-xs text-gray-300 hover:border-gray-600 hover:text-gray-100"
                >
                    移动到...
                </button>
            </div>

            {open && (
                <div className="fixed inset-0 z-50 flex items-center justify-center bg-gray-950/75 px-4">
                    <div className="w-full max-w-2xl rounded-2xl border border-gray-800 bg-gray-900 p-5 shadow-2xl">
                        <div className="flex items-start justify-between gap-4">
                            <div>
                                <h3 className="text-base font-semibold text-gray-100">选择目标文件夹</h3>
                                <p className="mt-1 text-sm text-gray-400">逐层进入目标目录，避免同名文件夹混淆。</p>
                            </div>
                            <button
                                onClick={closePicker}
                                className="rounded-md border border-gray-700 px-2 py-1 text-sm text-gray-300 hover:border-gray-600 hover:text-gray-100"
                            >
                                关闭
                            </button>
                        </div>

                        <div className="mt-4 flex flex-wrap items-center gap-1 text-sm">
                            {browserPath.map((step, index) => (
                                <button
                                    key={step.id ?? '__root__'}
                                    onClick={() => browseToStep(index)}
                                    className={`rounded-md px-2 py-1 ${index === browserPath.length - 1
                                        ? 'bg-blue-600 text-white'
                                        : 'bg-gray-800 text-gray-300 hover:bg-gray-700 hover:text-gray-100'
                                        }`}
                                >
                                    {step.name}
                                </button>
                            ))}
                        </div>

                        <div className="mt-4 flex items-center justify-between rounded-xl border border-gray-800 bg-gray-950/60 px-4 py-3">
                            <div>
                                <p className="text-xs text-gray-500">当前浏览目录</p>
                                <p className="text-sm text-gray-200">{currentTarget.name}</p>
                            </div>
                            <button
                                onClick={() => void moveTo(currentTarget.id, currentTarget.name)}
                                disabled={movingKey !== null || currentTarget.id === node.parent_id}
                                className="rounded-lg bg-blue-600 px-3 py-2 text-sm text-white hover:bg-blue-500 disabled:cursor-not-allowed disabled:opacity-50"
                            >
                                {movingKey === (currentTarget.id ?? '__root__') ? '移动中...' : currentTarget.id === node.parent_id ? '当前位置' : '移动到这里'}
                            </button>
                        </div>

                        <div className="mt-4 max-h-96 space-y-2 overflow-y-auto pr-1">
                            {loading && <p className="text-sm text-gray-500">加载目录中...</p>}

                            {!loading && folders.length === 0 && (
                                <p className="rounded-lg border border-gray-800 bg-gray-950/40 px-3 py-4 text-sm text-gray-500">
                                    当前目录下没有可进入的子文件夹。
                                </p>
                            )}

                            {!loading && folders.map((folder) => {
                                const isCurrentParent = folder.id === node.parent_id;
                                const isMoving = movingKey === folder.id;
                                return (
                                    <div
                                        key={folder.id}
                                        className="flex items-center justify-between gap-3 rounded-xl border border-gray-800 bg-gray-950/40 px-4 py-3"
                                    >
                                        <div className="min-w-0">
                                            <p className="truncate text-sm text-gray-100">{folder.name}</p>
                                            <p className="mt-1 text-xs text-gray-500">
                                                {isCurrentParent ? '当前父目录' : '进入后可继续选择更深层目录'}
                                            </p>
                                        </div>

                                        <div className="flex items-center gap-2">
                                            <button
                                                onClick={() => browseInto(folder)}
                                                className="rounded-md border border-gray-700 px-2.5 py-1.5 text-xs text-gray-300 hover:border-gray-600 hover:text-gray-100"
                                            >
                                                进入
                                            </button>
                                            <button
                                                onClick={() => void moveTo(folder.id, folder.name)}
                                                disabled={movingKey !== null || isCurrentParent}
                                                className="rounded-md bg-gray-700 px-2.5 py-1.5 text-xs text-gray-100 hover:bg-gray-600 disabled:cursor-not-allowed disabled:opacity-50"
                                            >
                                                {isMoving ? '移动中...' : isCurrentParent ? '当前位置' : '选这里'}
                                            </button>
                                        </div>
                                    </div>
                                );
                            })}
                        </div>

                        {error && <p className="mt-4 text-sm text-red-400">{error}</p>}
                    </div>
                </div>
            )}
        </div>
    );
}