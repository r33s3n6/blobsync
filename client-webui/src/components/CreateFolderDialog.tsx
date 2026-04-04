import { useEffect, useState } from 'react';

interface CreateFolderDialogProps {
    open: boolean;
    parentName: string;
    onClose: () => void;
    onCreate: (name: string) => Promise<void>;
}

export function CreateFolderDialog({
    open,
    parentName,
    onClose,
    onCreate,
}: CreateFolderDialogProps) {
    const [name, setName] = useState('');
    const [submitting, setSubmitting] = useState(false);
    const [error, setError] = useState<string | null>(null);

    useEffect(() => {
        if (!open) {
            setName('');
            setSubmitting(false);
            setError(null);
        }
    }, [open]);

    if (!open) {
        return null;
    }

    const handleSubmit = async () => {
        const trimmed = name.trim();
        if (!trimmed || submitting) {
            return;
        }

        setSubmitting(true);
        setError(null);
        try {
            await onCreate(trimmed);
            onClose();
        } catch (e: unknown) {
            const message = e instanceof Error ? e.message : String(e);
            setError(message);
        } finally {
            setSubmitting(false);
        }
    };

    return (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-gray-950/75 px-4">
            <div className="w-full max-w-md rounded-2xl border border-gray-800 bg-gray-900 p-5 shadow-2xl">
                <div className="mb-4">
                    <h3 className="text-base font-semibold text-gray-100">新建文件夹</h3>
                    <p className="mt-1 text-sm text-gray-400">当前位置：{parentName}</p>
                </div>

                <label className="mb-2 block text-xs text-gray-500">文件夹名称</label>
                <input
                    autoFocus
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                            void handleSubmit();
                        }
                    }}
                    placeholder="例如：旅行 2026"
                    className="w-full rounded-lg border border-gray-700 bg-gray-800 px-3 py-2 text-sm text-gray-100 outline-none focus:border-blue-500"
                />

                {error && <p className="mt-3 text-sm text-red-400">{error}</p>}

                <div className="mt-5 flex justify-end gap-2">
                    <button
                        onClick={onClose}
                        disabled={submitting}
                        className="rounded-lg border border-gray-700 px-3 py-2 text-sm text-gray-300 hover:border-gray-600 hover:text-gray-100 disabled:opacity-50"
                    >
                        取消
                    </button>
                    <button
                        onClick={() => void handleSubmit()}
                        disabled={submitting || !name.trim()}
                        className="rounded-lg bg-blue-600 px-3 py-2 text-sm text-white hover:bg-blue-500 disabled:cursor-not-allowed disabled:opacity-50"
                    >
                        {submitting ? '创建中...' : '创建'}
                    </button>
                </div>
            </div>
        </div>
    );
}